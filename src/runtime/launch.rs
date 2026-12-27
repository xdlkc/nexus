//! Admit each physical worker attempt separately, including a CLI fallback on
//! the same assignment. A budget hold must bypass normal worker error recovery.

use super::{
    HarnessKind, NexusRuntime, WorkerExecutionResult, WorkerLaunchContext, reporting_assignment,
    run_cli_harness_worker, run_pi_native_worker,
};
use crate::core::engine::Engine;
use crate::core::model::{AssignmentStatus, Effect, EffectKind, ReportStatus};
use crate::infra::budgets::{BUDGET_HOLD, Launch, LaunchKind, Reservation};
use crate::infra::effects::{MAX_EFFECT_ATTEMPTS, compute_backoff_ms};
use crate::infra::store::SqliteStore;
use crate::router::llm::{LlmClient, MissingLlmApiKey};
use crate::workers::driver::CliSpawnError;
use std::collections::BTreeSet;
use std::io::ErrorKind;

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

const RETRY_INSTRUCTIONS: &str = "修复后，在话题中点「切换模型」重新派发，可沿用当前模型。";

fn report_worker_failure(
    engine: &mut Engine,
    ticket_id: &str,
    status: ReportStatus,
    reason: &str,
    now: &str,
) -> anyhow::Result<()> {
    engine
        .record_worker_report_for_inputs(
            ticket_id,
            status,
            format!("{reason}{RETRY_INSTRUCTIONS}"),
            None,
            None,
            None,
            Some(&BTreeSet::new()),
            now,
        )
        .map_err(anyhow::Error::msg)?;
    clear_queued_launches(engine, ticket_id);
    Ok(())
}

/// Older versions could drop the final effect while leaving its assignment active.
/// Run this at startup, when there are no in-process worker attempts.
pub(super) fn recover_unscheduled_worker_assignments(
    engine: &mut Engine,
    now: &str,
) -> anyhow::Result<bool> {
    let scheduled: BTreeSet<_> = engine
        .state
        .effects
        .iter()
        .filter_map(|effect| match &effect.kind {
            EffectKind::LaunchAssignment {
                ticket_id,
                assignment_id,
            }
            | EffectKind::DeliverInputs {
                ticket_id,
                assignment_id,
                ..
            } => Some((ticket_id.as_str(), assignment_id.as_str())),
            _ => None,
        })
        .collect();
    let unscheduled: Vec<_> = engine
        .state
        .tickets
        .values()
        .filter(|ticket| ticket.is_open() && ticket.github_issue().is_none())
        .filter_map(|ticket| {
            let assignment = ticket.latest_assignment()?;
            (assignment.status != AssignmentStatus::Ended
                && !scheduled.contains(&(ticket.id.as_str(), assignment.id.as_str())))
            .then(|| ticket.id.clone())
        })
        .collect();
    for ticket_id in &unscheduled {
        report_worker_failure(
            engine,
            ticket_id,
            ReportStatus::Blocked,
            "服务重启时已没有待执行的派工。请查看「执行步骤」，确认此前的执行器已停止。",
            now,
        )?;
    }
    Ok(!unscheduled.is_empty())
}

fn configuration_problem(error: &anyhow::Error) -> Option<String> {
    if let Some(key) = error.downcast_ref::<MissingLlmApiKey>() {
        return Some(format!("缺少 `{}`，请配置模型凭据并重启 Nexus。", key.0));
    }
    let cli = error.downcast_ref::<CliSpawnError>()?;
    matches!(
        cli.source.kind(),
        ErrorKind::NotFound | ErrorKind::PermissionDenied
    )
    .then(|| {
        format!(
            "无法启动 `{}` CLI，请确认已安装且可从 Nexus 的 PATH 运行。",
            cli.program
        )
    })
}

#[derive(Debug, thiserror::Error)]
#[error("pi-native: {primary}; fallback: {fallback}")]
struct FallbackError {
    primary: anyhow::Error,
    fallback: anyhow::Error,
}

// Only stop immediately when every attempted harness needs a configuration fix.
fn blocking_problem(error: &anyhow::Error) -> Option<String> {
    if let Some(failure) = error.downcast_ref::<FallbackError>() {
        let primary = configuration_problem(&failure.primary)?;
        let fallback = configuration_problem(&failure.fallback)?;
        return Some(format!("{primary}备用执行器也无法启动。{fallback}"));
    }
    configuration_problem(error)
}

pub(super) fn record_worker_attempt_failure(
    engine: &mut Engine,
    mut effect: Effect,
    error: anyhow::Error,
    finished_at: chrono::DateTime<chrono::Utc>,
    tick_ms: i64,
) -> anyhow::Result<()> {
    let (ticket_id, assignment_id) = match &effect.kind {
        EffectKind::LaunchAssignment {
            ticket_id,
            assignment_id,
        }
        | EffectKind::DeliverInputs {
            ticket_id,
            assignment_id,
            ..
        } => (ticket_id, assignment_id),
        _ => unreachable!("worker attempt requires a dispatch effect"),
    };
    let now = finished_at.to_rfc3339();
    if let Some(problem) = blocking_problem(&error) {
        return report_worker_failure(engine, ticket_id, ReportStatus::Blocked, &problem, &now);
    }

    effect.attempts += 1;
    if effect.attempts >= MAX_EFFECT_ATTEMPTS {
        let reason = if let Some(failure) = error.downcast_ref::<FallbackError>() {
            let primary = configuration_problem(&failure.primary)
                .unwrap_or_else(|| "pi-native 模型请求失败。".to_owned());
            let fallback = configuration_problem(&failure.fallback)
                .unwrap_or_else(|| "备用执行器在完成前出错。".to_owned());
            format!("{primary}{fallback}")
        } else if let Some(cli) = error.downcast_ref::<CliSpawnError>() {
            format!("启动 `{}` CLI 时出错。", cli.program)
        } else {
            "执行器通信中断。".to_owned()
        };
        return report_worker_failure(
            engine,
            ticket_id,
            ReportStatus::Failed,
            &format!(
                "派工尝试 {} 次后仍未完成。{reason}请在「执行步骤」查看错误。",
                effect.attempts
            ),
            &now,
        );
    }

    // Inputs remain on the ticket. A single retry handles both initial work and
    // follow-ups that arrived during the failed attempt.
    clear_queued_launches(engine, ticket_id);
    let assignment = engine
        .state
        .tickets
        .get_mut(ticket_id)
        .unwrap()
        .latest_assignment_mut()
        .unwrap();
    assignment.status = AssignmentStatus::Pending;
    effect.key = format!("launch:{ticket_id}");
    effect.kind = EffectKind::LaunchAssignment {
        ticket_id: ticket_id.to_owned(),
        assignment_id: assignment_id.to_owned(),
    };
    effect.last_error = Some(error.to_string());
    effect.retry_after_ms = Some(
        finished_at.timestamp_millis().max(tick_ms) + compute_backoff_ms(effect.attempts) as i64,
    );
    engine.state.effects.push(effect);
    Ok(())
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
        let primary_failure = if ctx.target.harness == HarnessKind::PiNative {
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
            {
                let mut engine = self.engine.lock().unwrap();
                if reporting_assignment(&engine, launch.ticket_id, launch.assignment_id).is_none() {
                    return Ok(WorkerRun::Finished(Err(failure)));
                }
                let fallback = Launch {
                    target: &ctx.target,
                    kind: LaunchKind::Fallback,
                    ..launch
                };
                if reserve_worker_launch(&self.store, &mut engine, &fallback, switch_target)?
                    .is_none()
                {
                    return Ok(WorkerRun::FallbackHeld);
                }
            }
            Some(failure)
        } else {
            None
        };
        let result = run_cli_harness_worker(&ctx)
            .await
            .map_err(|fallback| match primary_failure {
                Some(primary) if !ctx.github_issue => FallbackError { primary, fallback }.into(),
                _ => fallback,
            });
        Ok(WorkerRun::Finished(result))
    }
}
