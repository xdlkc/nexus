//! GitHub issue delivery gate. GitHub, Git and model I/O happen outside
//! the engine lock. Only the still-current assignment can publish a decision.

use super::{IssueDelivery, NexusRuntime, reporting_assignment};
use crate::config::ReviewerConfig;
use crate::core::model::{
    AssignmentReport, CriterionStatus, ReportStatus, ReviewFinding, ReviewRecord, ReviewVerdict,
    Ticket,
};
use crate::infra::store::SqliteStore;
use crate::router::llm::LlmClient;
use crate::router::review::{prepare_review, run_review};
use crate::sop::{
    Github,
    evidence::{EvidenceBundle, EvidenceError},
};
use crate::workers::driver::WorkerExecutionResult;
use crate::workers::worktree::{VerifiedIssuePr, review::ReviewTarget, verify_issue_pr};
use std::collections::BTreeSet;

impl<J, L: LlmClient> NexusRuntime<J, L> {
    pub(super) async fn review_issue(
        &self,
        ticket_id: &str,
        target: &ReviewTarget,
        issue: &IssueDelivery,
        pr: &VerifiedIssuePr,
        consumed: &BTreeSet<String>,
        config: &ReviewerConfig,
    ) -> Result<(ReviewRecord, EvidenceBundle), &'static str> {
        let github = Github::new(issue.gh_bin.clone(), issue.repo.clone())
            .map_err(|_| "Invalid GitHub repository for independent review")?;
        let bundle = github
            .collect_evidence(
                ticket_id,
                &target.assignment_id,
                issue.number,
                pr.number,
                &target.branch,
            )
            .await
            .map_err(|error| match error {
                EvidenceError::Lookup => "Could not retrieve fresh PR evidence from GitHub",
                EvidenceError::Conflict(reason) => reason,
            })?;
        if bundle.head_oid != pr.head_oid || bundle.pr_url != pr.url {
            return Err("The PR changed before independent review");
        }
        let patch = target
            .committed_patch(&bundle.base_oid, &bundle.head_oid)
            .await?;
        let request = {
            let engine = self.engine.lock().unwrap();
            reporting_assignment(&engine, ticket_id, &target.assignment_id)
                .ok_or("The assignment changed before independent review")?;
            let ticket = &engine.state.tickets[ticket_id];
            prepare_review(config, &engine.state, ticket, consumed, &patch, &bundle)?
        };
        let record = run_review(&self.llm, request, config.timeout_seconds).await;

        // Recheck publication and local ownership after the slow model call.
        // The caller checks the running assignment again under the commit lock.
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            let current = verify_issue_pr(
                &target.dir,
                &issue.gh_bin,
                &issue.repo,
                &target.branch,
                true,
            )
            .await?;
            if current.as_ref() != Some(pr) || target.head_oid().await? != pr.head_oid {
                return Err("The PR or local commit changed during independent review");
            }
            Ok(())
        })
        .await
        .map_err(|_| "PR verification timed out after independent review")??;
        Ok((record, bundle))
    }
}

/// Called in the same critical section as record_worker_report_for_inputs.
/// A late callback cannot replace the report whose PR was verified.
pub(super) fn finalize(
    store: &SqliteStore,
    ticket: &mut Ticket,
    out: &mut WorkerExecutionResult,
    reported: Option<AssignmentReport>,
    result: Result<(ReviewRecord, EvidenceBundle), &'static str>,
) {
    let (record, bundle) = match result {
        Ok(review) => review,
        Err(reason) => return hold_review(out, reason),
    };
    if ticket.latest_assignment().is_none_or(|a| {
        a.ticket_id != ticket.id || a.id != record.assignment_id || a.pending_report != reported
    }) {
        return hold_review(out, "The worker report changed during review");
    }
    if let Err(reason) = cache_review_evidence(store, &bundle) {
        return hold_review(out, reason);
    }
    apply_review(out, &record);
    ticket.reviews.push(record);
}

fn cache_review_evidence(store: &SqliteStore, bundle: &EvidenceBundle) -> Result<(), &'static str> {
    let unavailable = "Could not save independent review evidence";
    let key = format!("evidence/{}/{}", bundle.ticket_id, bundle.assignment_id);
    // An explicit dashboard refresh may have completed while the model ran.
    if let Some(saved) = store.get_setting(&key).map_err(|_| unavailable)?
        && saved["collected_at"]
            .as_str()
            .is_some_and(|at| at >= bundle.collected_at.as_str())
    {
        if saved["head_oid"] != bundle.head_oid
            || saved["base_oid"] != bundle.base_oid
            || saved["pr_url"] != bundle.pr_url
        {
            return Err("PR evidence changed during independent review");
        }
        return Ok(());
    }
    let value = serde_json::to_value(bundle).map_err(|_| unavailable)?;
    store
        .set_setting(&key, &value, &bundle.collected_at)
        .map_err(|_| unavailable)
}

fn hold_review(out: &mut WorkerExecutionResult, reason: &str) {
    out.status = ReportStatus::Waiting;
    out.summary = format!("Independent review held delivery: {reason}");
    out.question = Some(format!(
        "{}\n\nPlease review {}. Should the worker make changes or retry verification?",
        out.summary,
        out.pull_request_url.as_deref().unwrap_or("the PR"),
    ));
}

fn apply_review(out: &mut WorkerExecutionResult, record: &ReviewRecord) {
    if record.verdict == ReviewVerdict::Approve {
        return;
    }
    let mut details = record.rationale.clone();
    for row in &record.criteria {
        let status = match row.status {
            CriterionStatus::Supported => continue,
            CriterionStatus::Unknown => "unverified",
            CriterionStatus::Contradicted => "contradicted",
        };
        details.push_str(&format!(
            "\n- Criterion #{} ({status}) {} — {}",
            row.criterion_id, row.text, row.reason
        ));
    }
    for finding in &record.findings {
        details.push_str("\n- ");
        match finding {
            ReviewFinding::General(comment) => details.push_str(comment),
            ReviewFinding::Addition {
                path,
                new_line,
                comment,
            } => {
                details.push_str(&format!("{path}:{new_line} — {comment}"));
            }
        }
    }
    if record.verdict == ReviewVerdict::Flag {
        hold_review(out, &details);
    } else {
        out.status = ReportStatus::Blocked;
        out.question = None;
        out.summary = format!("Independent review blocked {}.\n\n{details}", record.pr_url);
    }
}
