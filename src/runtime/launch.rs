//! Admit each physical worker attempt separately, including a CLI fallback on
//! the same assignment. A budget hold must bypass normal worker error recovery.

use super::{
    HarnessKind, NexusRuntime, WorkerExecutionResult, WorkerLaunchContext, reporting_assignment,
    run_cli_harness_worker, run_pi_native_worker,
};
use crate::core::engine::Engine;
use crate::core::model::{AssignmentStatus, EffectKind, ReportStatus};
use crate::infra::budgets::{BUDGET_HOLD, Launch, LaunchKind, Reservation};
use crate::infra::store::SqliteStore;
use crate::router::llm::{LlmClient, MissingApiKey};
use crate::workers::driver::UnavailableCli;
use std::collections::BTreeSet;

/// Older versions dropped exhausted launches without recording the outcome.
/// Only repair pending Web assignments with no durable launch or delivery.
/// Never start a second worker automatically on a preserved worktree.
pub(super) fn recover_unscheduled_web_assignments(engine: &mut Engine, now: &str) -> bool {
    let scheduled: BTreeSet<_> = engine
        .state
        .effects
        .iter()
        .filter_map(|effect| match &effect.kind {
            EffectKind::LaunchAssignment { assignment_id, .. }
            | EffectKind::DeliverInputs { assignment_id, .. } => Some(assignment_id),
            _ => None,
        })
        .collect();
    let stranded: Vec<_> = engine
        .state
        .tickets
        .values()
        .filter(|ticket| ticket.is_open() && ticket.mandate.source_id == "web-workspace")
        .filter(|ticket| {
            ticket.latest_assignment().is_some_and(|assignment| {
                assignment.status == AssignmentStatus::Pending
                    && assignment.latest_report.is_none()
                    && !scheduled.contains(&assignment.id)
            })
        })
        .map(|ticket| ticket.id.clone())
        .collect();
    for id in &stranded {
        let _ = engine.record_worker_report(
            id, ReportStatus::Blocked,
            "服务重启时没有找到这次派工的调度记录。请检查执行步骤与工具链，确认旧进程已停止后补充续办以重试。",
            None, None, None, now,
        );
    }
    !stranded.is_empty()
}

// Called under the engine lock after rechecking ownership. A hold ends this
// attempt without consuming unread inputs or scheduling issue verification.
pub(super) fn reserve_worker_launch(
    store: &SqliteStore,
    engine: &mut Engine,
    launch: &Launch<'_>,
    switch_target: bool,
) -> anyhow::Result<Option<usize>> {
    let ticket = engine.state.tickets.get_mut(launch.ticket_id).unwrap();
    let issue = ticket.github_issue().is_some();
    let assignment = ticket.latest_assignment_mut().unwrap();
    if issue {
        assignment.status = AssignmentStatus::Running;
    }
    let previous =
        switch_target.then(|| std::mem::replace(&mut assignment.target, launch.target.clone()));
    // A long-running Pi call or preflight can cross midnight during one tick.
    let at = chrono::Utc::now();
    let reason = match store.reserve_launch(launch, at, issue.then_some(&engine.state)) {
        Ok(Reservation::Granted { native_max_turns }) => return Ok(Some(native_max_turns)),
        Ok(Reservation::Denied { reason }) => reason,
        Err(error) => {
            eprintln!("Cannot reserve execution credits: {error}");
            "Cannot verify available credits. Check the policy and database.".to_owned()
        }
    };
    if let Some(target) = previous {
        let ticket = engine.state.tickets.get_mut(launch.ticket_id).unwrap();
        ticket.latest_assignment_mut().unwrap().target = target;
    }
    let now = at.to_rfc3339();
    let summary = format!(
        "{BUDGET_HOLD}{} {}. {reason}",
        launch.target.harness.as_str(),
        launch.kind.as_str()
    );
    let question = format!(
        "{summary} Please review execution budgets in Settings and reply to resume once this attempt is within budget."
    );
    engine
        .record_worker_report_for_inputs(
            launch.ticket_id,
            ReportStatus::Waiting,
            summary,
            Some(question),
            None,
            None,
            Some(&BTreeSet::new()),
            &now,
        )
        .map_err(anyhow::Error::msg)?;
    clear_queued_launches(engine, launch.ticket_id);
    store.save_engine_state(&engine.state, &now)?;
    Ok(None)
}

pub(super) fn clear_queued_launches(engine: &mut Engine, ticket_id: &str) {
    engine.state.effects.retain(|queued| match &queued.kind {
        EffectKind::LaunchAssignment { ticket_id: tid, .. }
        | EffectKind::DeliverInputs { ticket_id: tid, .. } => tid != ticket_id,
        _ => true,
    });
}

pub(super) enum WorkerRun {
    Finished(anyhow::Result<WorkerExecutionResult>),
    FallbackHeld,
}

impl<J, L: LlmClient> NexusRuntime<J, L> {
    /// The first attempt already holds a reservation. Keep harness failures
    /// distinct from a hold so only worker results enter issue verification.
    pub(super) async fn run_harness(
        &self,
        mut ctx: WorkerLaunchContext,
        launch: Launch<'_>,
    ) -> anyhow::Result<WorkerRun> {
        let mut native_failure = None;
        if ctx.target.harness == HarnessKind::PiNative {
            let failure = match run_pi_native_worker(
                &self.llm,
                &ctx,
                std::time::Duration::from_secs(5),
            )
            .await
            {
                Ok(result) => return Ok(WorkerRun::Finished(Ok(result))),
                Err(error) => error,
            };
            let configured = if ctx.github_issue {
                self.config
                    .lock()
                    .unwrap()
                    .github_issue_worker()
                    .filter(|target| target.harness != HarnessKind::PiNative)
                    .cloned()
            } else {
                None
            };
            let switch_target = configured.is_some();
            if let Some(target) = configured {
                ctx.target = target;
            } else {
                ctx.target.harness = HarnessKind::Codex;
                ctx.target.provider = "openai".to_owned();
                ctx.target.model = "gpt-6-astra".to_owned();
            }
            // Pi may have been stopped or superseded while awaiting the model.
            let mut engine = self.engine.lock().unwrap();
            if reporting_assignment(&engine, launch.ticket_id, launch.assignment_id).is_none() {
                return Ok(WorkerRun::Finished(Err(failure)));
            }
            let fallback = Launch {
                target: &ctx.target,
                kind: LaunchKind::Fallback,
                ..launch
            };
            if reserve_worker_launch(&self.store, &mut engine, &fallback, switch_target)?.is_none()
            {
                return Ok(WorkerRun::FallbackHeld);
            }
            native_failure = Some(failure);
        }
        let result = run_cli_harness_worker(&ctx).await;
        // An unavailable fallback does not make a temporary model failure permanent.
        // Only include known configuration errors in the public report.
        if !ctx.github_issue
            && let Err(error) = &result
            && error.is::<UnavailableCli>()
            && let Some(native) = native_failure
        {
            if let Some(key) = native.downcast_ref::<MissingApiKey>() {
                return Ok(WorkerRun::Finished(result.map_err(|err| {
                    err.context(format!("缺少 {}，备用执行器也不可用", key.0))
                })));
            }
            return Ok(WorkerRun::Finished(Err(native)));
        }
        Ok(WorkerRun::Finished(result))
    }
}
