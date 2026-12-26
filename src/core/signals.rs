//! Human review of inferred Jev recommendations. The original Ignore decision
//! remains immutable, including after promotion to a ticket.

use super::engine::{Engine, EngineState};
use super::gate::{SourceAdmissionPolicy, evaluate_gate_strength};
use super::model::{
    AcceptMode, AdmissionStrength, DecisionOutcome, EffectKind, ExecutionTarget, SourceKindId,
    Trigger,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpecBrief {
    pub goal: String,
    pub assumptions: Vec<String>,
    pub acceptance_criteria: Vec<String>,
    pub non_goals: Vec<String>,
}

impl SpecBrief {
    pub fn validate(mut self, assumptions_confirmed: bool) -> Result<Self, &'static str> {
        // Reviewers judge the outcome. Reject blank or placeholder-only entries
        // without requiring a particular language or a numeric threshold.
        let missing = |text: &str| {
            !text.chars().any(char::is_alphanumeric)
                || matches!(
                    text.to_ascii_lowercase().as_str(),
                    "todo" | "tbd" | "n/a" | "待定" | "待补充"
                )
        };
        self.goal = self.goal.trim().to_owned();
        if missing(&self.goal) {
            return Err("请填写明确的目标");
        }
        for items in [
            &mut self.assumptions,
            &mut self.acceptance_criteria,
            &mut self.non_goals,
        ] {
            for item in items.iter_mut() {
                *item = item.trim().to_owned();
            }
            items.retain(|item| !item.is_empty());
        }
        if self.acceptance_criteria.is_empty()
            || self.acceptance_criteria.iter().any(|item| missing(item))
        {
            return Err("请至少填写一条可验证的验收标准");
        }
        if !self.assumptions.is_empty() && !assumptions_confirmed {
            return Err("请先确认所有假设");
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SignalStatus {
    Pending,
    Approved {
        ticket_id: String,
        resolved_at: String,
    },
    Dismissed {
        resolved_at: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signal {
    pub decision_id: String,
    pub thread_key: String,
    pub trigger_ids: Vec<String>,
    pub source_id: String,
    pub source_kind: SourceKindId,
    pub suggested_target: ExecutionTarget,
    pub matched_rule_ids: Vec<String>,
    pub created_at: String,
    #[serde(flatten)]
    pub status: SignalStatus,
}

impl Signal {
    pub fn source_repo(&self) -> Option<&str> {
        self.thread_key
            .strip_prefix("github:issue:")
            .or_else(|| self.thread_key.strip_prefix("github:pr:"))?
            .rsplit_once('#')
            .map(|(repo, _)| repo)
    }

    /// A trigger ID alone does not uniquely identify a conversation across
    /// adapter accounts. Never show or authorize a replacement from another source.
    pub(crate) fn message<'a>(&self, state: &'a EngineState, id: &str) -> Option<&'a Trigger> {
        state.triggers.get(id).filter(|trigger| {
            trigger.id == id
                && trigger.thread_key == self.thread_key
                && trigger.source_id == self.source_id
                && trigger.source_kind == self.source_kind
        })
    }

    /// Check the entire reviewed batch against live state. Checking only the
    /// queue would miss newer messages that have already gone through Jev.
    pub(crate) fn check_admission(
        &self,
        state: &EngineState,
        policy: &SourceAdmissionPolicy,
    ) -> Result<(), &'static str> {
        let decision = state
            .decisions
            .get(&self.decision_id)
            .ok_or("原始决策不存在")?;
        if self.status != SignalStatus::Pending
            || decision.id != self.decision_id
            || decision.outcome != DecisionOutcome::Ignore
            || decision.ticket_id.is_some()
            || decision.thread_key != self.thread_key
            || decision.trigger_ids != self.trigger_ids
            || self.trigger_ids.is_empty()
            || decision.target.as_ref() != Some(&self.suggested_target)
            || decision.would_accept_rule_ids != self.matched_rule_ids
            || self.matched_rule_ids.is_empty()
        {
            return Err("信号与原始决策不一致");
        }
        let thread = state
            .threads
            .get(&self.thread_key)
            .filter(|thread| {
                thread.thread_key == self.thread_key
                    && thread.source_id == self.source_id
                    && thread.source_kind == self.source_kind
            })
            .ok_or("原始会话不存在或来源已变更")?;
        if thread.closed_outcome.is_some() || !thread.subscribed_tickets.is_empty() {
            return Err("该会话已关闭或已有负责的工单");
        }
        if !thread.queued_trigger_ids.is_empty()
            || thread.decision_ids.last() != Some(&self.decision_id)
            || !thread.trigger_ids.ends_with(&self.trigger_ids)
        {
            return Err("该会话已有新消息或新决策，请查看最新信号");
        }
        let mode = state.accept_mode.unwrap_or(AcceptMode::Observe);
        for id in &self.trigger_ids {
            let trigger = self
                .message(state, id)
                .ok_or("原始消息不存在或来源已变更")?;
            if trigger.addressed_agent
                || evaluate_gate_strength(
                    &trigger.actor_id,
                    trigger.actor_is_bot,
                    trigger.addressed_agent,
                    policy,
                    mode,
                ) != AdmissionStrength::Inferred
            {
                return Err("原始消息不再符合当前准入规则");
            }
        }
        Ok(())
    }
}

impl Engine {
    /// Called exclusively from Jev's matched Observe branch. Other Ignore
    /// decisions (including Tier 2 decisions with rule IDs) are never promoted.
    pub(crate) fn record_observed_signal(&mut self, decision_id: &str, origin: &Trigger) {
        let decision = &self.state.decisions[decision_id];
        let Some(target) = &decision.target else {
            return;
        };
        self.state.signals.insert(
            decision_id.to_owned(),
            Signal {
                decision_id: decision_id.to_owned(),
                thread_key: decision.thread_key.clone(),
                trigger_ids: decision.trigger_ids.clone(),
                source_id: origin.source_id.clone(),
                source_kind: origin.source_kind,
                suggested_target: target.clone(),
                matched_rule_ids: decision.would_accept_rule_ids.clone(),
                created_at: decision.at.clone(),
                status: SignalStatus::Pending,
            },
        );
    }

    /// Operates on a staged snapshot after the repository and brief are validated.
    pub(crate) fn approve_signal(
        &mut self,
        decision_id: &str,
        repo: String,
        spec: SpecBrief,
        policy: &SourceAdmissionPolicy,
        now: &str,
    ) -> Result<String, String> {
        let signal = &self.state.signals[decision_id];
        signal.check_admission(&self.state, policy)?;
        let origin = signal.trigger_ids.last().unwrap().clone();
        let target = signal.suggested_target.clone();
        let rule_ids = signal.matched_rule_ids.clone();
        let thread_key = signal.thread_key.clone();

        // Observe drained this exact batch. Restore it on the checked, empty
        // queue so the new Accept decision records every reviewed trigger.
        self.state
            .threads
            .get_mut(&thread_key)
            .unwrap()
            .queued_trigger_ids = signal.trigger_ids.clone();
        let title: String = spec
            .goal
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(72)
            .collect();
        let ticket_id = self.accept_ticket(
            &origin,
            title,
            Some(repo),
            AdmissionStrength::Inferred,
            rule_ids,
            target,
            None,
            now,
        )?;
        self.state
            .tickets
            .get_mut(&ticket_id)
            .unwrap()
            .approved_spec = Some(spec);
        self.state.signals.get_mut(decision_id).unwrap().status = SignalStatus::Approved {
            ticket_id: ticket_id.clone(),
            resolved_at: now.to_owned(),
        };
        self.state.effects.retain(|effect| {
            !matches!(
                &effect.kind, EffectKind::RunEval { thread_key: key, .. } if *key == thread_key
            )
        });
        Ok(ticket_id)
    }
}
