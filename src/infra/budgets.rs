//! Worker execution credits estimate resource allocation. Harnesses do not report
//! comparable billing data. A credit is charged once per admitted harness call.

use crate::core::model::{ExecutionTarget, HarnessKind, ThinkEffort};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_NATIVE_MAX_TURNS: u32 = 28;
pub(crate) const BUDGET_HOLD: &str = "Execution budget paused the ";

/// An absent policy disables accounting. An absent cap leaves that dimension unlimited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BudgetPolicy {
    pub ticket_credit_cap: Option<u32>,
    pub repo_daily_cap: Option<u32>,
    pub global_daily_cap: Option<u32>,
    pub max_attempts: Option<u32>,
    pub max_ticket_age_seconds: Option<u32>,
    pub native_max_turns: u32,
    pub target_weights: BTreeMap<String, u32>,
}

impl Default for BudgetPolicy {
    fn default() -> Self {
        Self {
            ticket_credit_cap: None,
            repo_daily_cap: None,
            global_daily_cap: None,
            max_attempts: None,
            max_ticket_age_seconds: None,
            native_max_turns: DEFAULT_NATIVE_MAX_TURNS,
            target_weights: BTreeMap::new(),
        }
    }
}

impl BudgetPolicy {
    pub(crate) fn from_setting(value: serde_json::Value) -> anyhow::Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        // Serde also accepts positional arrays for structs with default fields.
        anyhow::ensure!(value.is_object(), "Expected a budget policy object");
        let policy: Self = serde_json::from_value(value)?;
        policy.validate()?;
        Ok(Some(policy))
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.native_max_turns > 0,
            "native_max_turns must be positive"
        );
        anyhow::ensure!(
            self.max_attempts != Some(0),
            "max_attempts must be positive"
        );
        anyhow::ensure!(
            self.max_ticket_age_seconds != Some(0),
            "max_ticket_age_seconds must be positive"
        );
        for (key, credits) in &self.target_weights {
            let mut parts = key.split(':');
            let harness = parts.next().unwrap_or_default();
            let model = parts.next();
            let effort = parts.next();
            anyhow::ensure!(
                HarnessKind::parse(harness).is_some_and(|kind| kind.as_str() == harness)
                    && !key.chars().any(|c| c.is_whitespace() || c.is_control())
                    && parts.next().is_none()
                    && effort.is_none_or(|s| ThinkEffort::parse(s).is_some())
                    && model.is_none_or(|name| {
                        name.split_once('/').is_some_and(|(provider, model)| {
                            !provider.is_empty() && !model.is_empty()
                        })
                    }),
                "Use a harness or harness:provider/model[:effort] as the target weight key"
            );
            anyhow::ensure!(*credits > 0, "Target weights must be positive");
        }
        Ok(())
    }

    pub fn credits(&self, target: &ExecutionTarget) -> u32 {
        let harness = target.harness.as_str();
        let model = format!("{harness}:{}/{}", target.provider, target.model);
        let exact = format!("{model}:{}", target.think_effort.as_str());
        self.target_weights
            .get(&exact)
            .or_else(|| self.target_weights.get(&model))
            .or_else(|| self.target_weights.get(harness))
            .copied()
            .unwrap_or(1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchKind {
    Launch,
    Continuation,
    Fallback,
}

impl LaunchKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Continuation => "continuation",
            Self::Fallback => "fallback",
        }
    }
}

pub struct Launch<'a> {
    pub ticket_id: &'a str,
    pub ticket_created_at: &'a str,
    pub assignment_id: &'a str,
    pub repo: Option<&'a str>,
    pub target: &'a ExecutionTarget,
    pub kind: LaunchKind,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reservation {
    Granted { native_max_turns: usize },
    Denied { reason: String },
}

#[derive(Debug, Serialize)]
pub struct Allocation {
    pub used: i64,
    pub cap: Option<u32>,
    pub remaining: Option<i64>,
}

impl Allocation {
    pub(crate) fn new(used: i64, cap: Option<u32>) -> Self {
        Self {
            used,
            cap,
            remaining: cap.map(|limit| (i64::from(limit) - used).max(0)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RepoUsage {
    pub repo: String,
    pub credits: Allocation,
}

#[derive(Debug, Serialize)]
pub struct TicketUsage {
    pub ticket_id: String,
    pub attempts: i64,
    pub credits: Allocation,
}

#[derive(Debug, Serialize)]
pub struct BudgetUsage {
    pub policy: Option<BudgetPolicy>,
    pub day_start_ms: i64,
    pub global: Allocation,
    pub repositories: Vec<RepoUsage>,
    pub top_tickets: Vec<TicketUsage>,
}
