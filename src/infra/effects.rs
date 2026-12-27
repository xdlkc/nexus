//! Durable `Effects` queue backoff calculation and `Outbox` delivery state transitions.

use crate::core::engine::Engine;
use crate::core::model::{Effect, EffectKind, OutboxStatus};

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
            EffectKind::LaunchAssignment { ticket_id, .. } => {
                engine.state.dependencies_satisfied(ticket_id)
            }
            EffectKind::DeliverInputs {
                ticket_id,
                assignment_id,
                ..
            } => {
                engine.state.dependencies_satisfied(ticket_id)
                    && !engine.state.effects.iter().any(|queued| {
                        // The retry will pick up these inputs when building its prompt.
                        queued.retry_after_ms.is_some()
                            && matches!(&queued.kind, EffectKind::LaunchAssignment {
                                ticket_id: retry_ticket, assignment_id: retry_assignment,
                            } if retry_ticket == ticket_id && retry_assignment == assignment_id)
                    })
            }
            EffectKind::RunEval { .. } | EffectKind::SendOutbox { .. } => true,
        }
    })?;
    Some(engine.state.effects.remove(index))
}

pub fn retry_github_issue_eval(engine: &mut Engine, mut effect: Effect, error: String, now_ms: i64) {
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

/// Records a failed `Effect` attempt; re-queues it if `attempts < MAX_EFFECT_ATTEMPTS`.
pub fn record_effect_failure(engine: &mut Engine, mut effect: Effect, err: impl Into<String>) {
    effect.attempts += 1;
    let err_str = err.into();
    effect.last_error = Some(err_str.clone());

    if effect.attempts < MAX_EFFECT_ATTEMPTS {
        engine.state.effects.push(effect);
    } else if let crate::core::model::EffectKind::SendOutbox { outbox_id } = &effect.kind
        && let Some(msg) = engine.state.outbox.get_mut(outbox_id) {
            msg.status = OutboxStatus::Dropped;
            msg.last_error = Some(err_str.clone());
            if let Some(tid) = msg.ticket_id.clone()
                && let Some(ticket) = engine.state.tickets.get_mut(&tid) {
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
