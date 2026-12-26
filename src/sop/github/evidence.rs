//! GitHub's view of one PR commit. Local branch state is deliberately not persisted here.

use super::{Check, Github, IssueReference, valid_sha};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct EvidenceBundle {
    pub ticket_id: String,
    pub assignment_id: String,
    pub issue_number: u64,
    pub pr_url: String,
    pub head_oid: String,
    pub base_oid: String,
    pub is_draft: bool,
    pub checks: Checks,
    pub changed_files: ChangedFiles,
    pub risk_reasons: Vec<RiskReason>,
    pub collected_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Checks {
    pub outcome: CheckOutcome,
    pub items: Vec<CheckResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Success,
    Failed,
    Pending,
    Missing,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub outcome: CheckOutcome,
    // Keep the GitHub conclusion visible even for SOP-accepted SKIPPED and NEUTRAL.
    pub detail: String,
}

/// CheckRun and legacy StatusContext have different fields. A failure takes
/// precedence over pending checks regardless of their order in the rollup.
pub(super) fn classify_checks(checks: Vec<Check>) -> Checks {
    use CheckOutcome::*;
    let mut items = Vec::with_capacity(checks.len());
    for check in checks {
        let status = check.status.as_deref().unwrap_or_default();
        let conclusion = check.conclusion.as_deref().unwrap_or_default();
        let state = check.state.as_deref().unwrap_or_default();
        let outcome = match (status, conclusion, state) {
            ("COMPLETED", "SUCCESS" | "SKIPPED" | "NEUTRAL", _) | ("", "", "SUCCESS") => Success,
            ("COMPLETED", _, _) | ("", "", "FAILURE" | "ERROR") => Failed,
            _ => Pending,
        };
        let name = check
            .name
            .filter(|s| !s.is_empty())
            .or(check.context)
            .unwrap_or_default();
        let name = match check.workflow_name.filter(|s| !s.is_empty()) {
            Some(workflow) => format!("{workflow} / {name}"),
            None => name,
        };
        let detail = [conclusion, status, state]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        items.push(CheckResult {
            name,
            outcome,
            detail: detail.to_owned(),
        });
    }
    let outcome = if items.is_empty() {
        Missing
    } else if items.iter().any(|check| check.outcome == Failed) {
        Failed
    } else if items.iter().any(|check| check.outcome == Pending) {
        Pending
    } else {
        Success
    };
    Checks { outcome, items }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChangedFiles {
    pub total: Option<usize>,
    pub paths: Vec<String>,
    pub incomplete: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RiskReason {
    pub kind: RiskKind,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    Migration,
    Authentication,
    CiWorkflow,
    TestInfrastructure,
}

// Keep one concrete example per risk so a large test change cannot obscure
// a migration or authentication change in the review summary.
fn review_risks(paths: &[String]) -> Vec<RiskReason> {
    use RiskKind::*;
    let mut reasons = Vec::<RiskReason>::new();
    for path in paths {
        let mut flag = |kind| {
            if !reasons.iter().any(|r| r.kind == kind) {
                reasons.push(RiskReason {
                    kind,
                    path: path.clone(),
                });
            }
        };
        let lower = path.to_ascii_lowercase();
        if lower.starts_with(".github/workflows/")
            || lower.starts_with(".github/actions/")
            || lower.starts_with(".circleci/")
            || matches!(lower.as_str(), ".gitlab-ci.yml" | "jenkinsfile")
        {
            flag(CiWorkflow);
        }
        for part in lower.split(['/', '.', '_', '-']) {
            match part {
                "migration" | "migrations" | "migrate" => flag(Migration),
                "auth" | "authn" | "authz" | "authentication" | "authorization" | "oauth"
                | "oauth2" | "login" | "logout" | "signin" | "signup" | "oidc" | "sso" | "jwt"
                | "session" | "sessions" | "password" => flag(Authentication),
                "tests" | "test" | "testing" | "fixtures" | "conftest" | "pytest" | "jest"
                | "vitest" | "playwright" | "e2e" => flag(TestInfrastructure),
                _ => {}
            }
        }
    }
    reasons
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrEvidence {
    state: String,
    url: String,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_oid: String,
    is_draft: bool,
    closing_issues_references: Vec<IssueReference>,
    status_check_rollup: Option<Vec<Check>>,
    changed_files: Option<usize>,
    files: Option<Vec<PrFile>>,
}

#[derive(Deserialize)]
struct PrFile {
    path: String,
}

pub(crate) enum EvidenceError {
    Lookup,
    Conflict(&'static str),
}

impl Github {
    pub(crate) fn pr_url(&self, number: u64) -> String {
        format!("https://github.com/{}/pull/{number}", self.repo)
    }

    pub(crate) async fn collect_evidence(
        &self,
        ticket_id: &str,
        assignment_id: &str,
        issue: u64,
        number: u64,
        branch: &str,
    ) -> Result<EvidenceBundle, EvidenceError> {
        use EvidenceError::*;
        let pr: PrEvidence = self
            .pr_view(
                number,
                concat!(
                    "url,state,headRefName,headRefOid,baseRefOid,isDraft,",
                    "closingIssuesReferences,statusCheckRollup,changedFiles,files"
                ),
            )
            .await
            .map_err(|_| Lookup)?;
        if !pr.url.eq_ignore_ascii_case(&self.pr_url(number)) || pr.head_ref_name != branch {
            return Err(Conflict("GitHub returned a different PR or issue branch"));
        }
        if !matches!(pr.state.as_str(), "OPEN" | "MERGED") {
            return Err(Conflict("The PR was closed without merging"));
        }
        if !pr
            .closing_issues_references
            .iter()
            .any(|reference| reference.matches(&self.repo, issue))
        {
            return Err(Conflict(
                "The PR does not close this issue in its repository",
            ));
        }
        if !valid_sha(&pr.head_ref_oid) || !valid_sha(&pr.base_ref_oid) {
            return Err(Lookup);
        }
        // GitHub can return fewer file nodes than changedFiles. Never infer
        // complete risk coverage from the length of the returned page alone.
        let listed = pr.files.as_ref().map(Vec::len);
        let mut paths: Vec<_> = pr
            .files
            .unwrap_or_default()
            .into_iter()
            .map(|file| file.path)
            .filter(|path| !path.is_empty())
            .collect();
        paths.sort_unstable();
        paths.dedup();
        let incomplete = listed != Some(paths.len()) || pr.changed_files != Some(paths.len());
        Ok(EvidenceBundle {
            ticket_id: ticket_id.to_owned(),
            assignment_id: assignment_id.to_owned(),
            issue_number: issue,
            pr_url: self.pr_url(number),
            head_oid: pr.head_ref_oid.to_ascii_lowercase(),
            base_oid: pr.base_ref_oid.to_ascii_lowercase(),
            is_draft: pr.is_draft,
            checks: classify_checks(pr.status_check_rollup.unwrap_or_default()),
            risk_reasons: review_risks(&paths),
            changed_files: ChangedFiles {
                total: pr.changed_files,
                paths,
                incomplete,
            },
            collected_at: chrono::Utc::now().to_rfc3339(),
        })
    }
}
