//! Durable `Effects` queue backoff calculation and `Outbox` delivery state transitions.

use crate::core::engine::Engine;
use crate::core::model::{AssignmentStatus, Effect, EffectKind, OutboxStatus, ReportStatus};
use std::collections::BTreeSet;

/// Maximum number of retry attempts before a failed side effect is dropped.
pub const MAX_EFFECT_ATTEMPTS: u32 = 5;

/// Computes exponential backoff in milliseconds (`min(1000 * 2^attempts, 60_000)`).
pub fn compute_backoff_ms(attempts: u32) -> u64 {
    let shift = attempts.min(6);
    (1_000_u64.saturating_mul(1 << shift)).min(60_000)
}

/// Pops the next ready `Effect` from `EngineState.effects` (FIFO).
pub fn pop_next_effect(engine: &mut Engine) -> Option<Effect> {
    pop_next_effect_at(engine, chrono::Utc::now().timestamp_millis())
}

pub fn pop_next_effect_at(engine: &mut Engine, now_ms: i64) -> Option<Effect> {
    let index = engine.state.effects.iter().position(|effect| {
        if effect
            .retry_after_ms
            .is_some_and(|retry_at| retry_at > now_ms)
        {
            return false;
        }
        match &effect.kind {
            EffectKind::LaunchAssignment { ticket_id, .. }
            | EffectKind::DeliverInputs { ticket_id, .. } => {
                engine.state.dependencies_satisfied(ticket_id)
            }
            EffectKind::RunEval { .. } | EffectKind::SendOutbox { .. } => true,
        }
    })?;
    Some(engine.state.effects.remove(index))
}

pub fn retry_github_issue_eval(
    engine: &mut Engine,
    mut effect: Effect,
    error: String,
    now_ms: i64,
) {
    debug_assert!(matches!(&effect.kind, EffectKind::RunEval { .. }));
    effect.attempts = effect.attempts.saturating_add(1);
    let delay = if effect.attempts >= MAX_EFFECT_ATTEMPTS {
        300_000
    } else {
        compute_backoff_ms(effect.attempts) as i64
    };
    effect.retry_after_ms = Some(now_ms.saturating_add(delay));
    effect.last_error = Some(error);
    engine.state.effects.push(effect);
}

/// Retry the current launch at most once per due time. A terminal failure
/// uses the same report, outbox and briefing path as a worker callback.
pub(crate) fn record_launch_failure(
    engine: &mut Engine,
    mut effect: Effect,
    reason: String,
    permanent: bool,
    consumed: Option<&BTreeSet<String>>,
    now: &str,
    now_ms: i64,
) {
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
        _ => return,
    };
    let Some(assignment) = engine
        .state
        .tickets
        .get_mut(ticket_id)
        .filter(|t| t.is_open())
        .and_then(|t| t.latest_assignment_mut())
        .filter(|a| a.id == *assignment_id && a.status != AssignmentStatus::Ended)
    else {
        return;
    };
    effect.attempts = effect.attempts.saturating_add(1);
    if !permanent && effect.attempts < MAX_EFFECT_ATTEMPTS {
        // Progress may already have set Running. The next launch requires Pending.
        assignment.status = AssignmentStatus::Pending;
        effect.retry_after_ms =
            Some(now_ms.saturating_add(compute_backoff_ms(effect.attempts) as i64));
        effect.last_error = Some(reason);
        engine.state.effects.push(effect);
        return;
    }
    let (status, summary) = if permanent {
        (
            ReportStatus::Blocked,
            format!("{reason}。修复后请回复或补充续办以重试。"),
        )
    } else {
        (
            ReportStatus::Failed,
            format!(
                "执行器连续 {} 次启动失败。{reason}。检查工具链和网络后请回复或补充续办以重试。",
                effect.attempts
            ),
        )
    };
    // Preserve follow-ups received after this prompt was assembled.
    let _ = engine.record_worker_report_for_inputs(
        ticket_id, status, summary, None, None, None, consumed, now,
    );
}

/// Records a failed `Effect` attempt; re-queues it if `attempts < MAX_EFFECT_ATTEMPTS`.
pub fn record_effect_failure(engine: &mut Engine, mut effect: Effect, err: impl Into<String>) {
    let err_str = err.into();
    if matches!(
        effect.kind,
        EffectKind::LaunchAssignment { .. } | EffectKind::DeliverInputs { .. }
    ) {
        let now = chrono::Utc::now();
        return record_launch_failure(
            engine,
            effect,
            err_str,
            false,
            None,
            &now.to_rfc3339(),
            now.timestamp_millis(),
        );
    }
    effect.attempts = effect.attempts.saturating_add(1);
    effect.last_error = Some(err_str.clone());

    if effect.attempts < MAX_EFFECT_ATTEMPTS {
        engine.state.effects.push(effect);
    } else if let crate::core::model::EffectKind::SendOutbox { outbox_id } = &effect.kind
        && let Some(msg) = engine.state.outbox.get_mut(outbox_id)
    {
        msg.status = OutboxStatus::Dropped;
        msg.last_error = Some(err_str.clone());
        if let Some(tid) = msg.ticket_id.clone()
            && let Some(ticket) = engine.state.tickets.get_mut(&tid)
        {
            ticket.delivery_error = Some(err_str);
        }
    }
}

/// Marks an `OutboxMessage` as successfully delivered (`Sent`).
pub fn mark_outbox_sent(engine: &mut Engine, outbox_id: &str) {
    if let Some(msg) = engine.state.outbox.get_mut(outbox_id) {
        msg.status = OutboxStatus::Sent;
        msg.last_error = None;
    }
}
