//! Merge gates are derived from the same durable ticket snapshot as the effect queue.
use super::engine::{Engine, EngineState, IntakeDisposition, has_unread_human_input};
use super::model::{AdmissionStrength, ChannelAddress, EffectKind, SourceKindId, Ticket, Trigger};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketDependency {
    pub child_id: String,
    pub prerequisite_ids: BTreeSet<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyState {
    Waiting,
    Satisfied,
    Failed,
}

#[derive(Debug, Serialize)]
pub struct PrerequisiteStatus<'a> {
    pub ticket_id: &'a str,
    pub title: &'a str,
    pub state: DependencyState,
    pub reason: &'static str,
    pub merged_prs: usize,
    pub total_prs: usize,
}

#[derive(Debug, Serialize)]
pub struct DependencyProgress {
    pub state: DependencyState,
    pub satisfied: usize,
    pub total: usize,
}

impl Ticket {
    /// Only use a bound repository or an explicit origin. A dashboard default
    /// or a repository mentioned in free text cannot authorize an edge.
    pub fn dependency_repo(&self) -> Option<&str> {
        self.github_issue()
            .map(|(repo, _)| repo)
            .or(self.repo.as_deref())
            .or_else(|| {
                self.origin_thread_key
                    .strip_prefix("web:repo:")?
                    .split_once(':')
                    .map(|(repo, _)| repo)
            })
            .or_else(|| {
                self.origin_thread_key
                    .strip_prefix("github:pr:")?
                    .split_once('#')
                    .map(|(repo, _)| repo)
            })
            .filter(|repo| !repo.trim().is_empty())
    }
}

impl EngineState {
    pub fn prerequisites(&self, child_id: &str) -> impl Iterator<Item = PrerequisiteStatus<'_>> {
        self.dependencies
            .get(child_id)
            .into_iter()
            .flat_map(move |edge| {
                let repo = self
                    .tickets
                    .get(&edge.child_id)
                    .and_then(Ticket::dependency_repo);
                edge.prerequisite_ids
                    .iter()
                    .map(move |id| self.prerequisite_status(id, repo))
            })
    }

    fn prerequisite_status<'a>(
        &'a self,
        id: &'a str,
        repo: Option<&str>,
    ) -> PrerequisiteStatus<'a> {
        let mut status = PrerequisiteStatus {
            ticket_id: id,
            title: "",
            state: DependencyState::Failed,
            reason: "missing_ticket",
            merged_prs: 0,
            total_prs: 0,
        };
        let Some(ticket) = self.tickets.get(id) else {
            return status;
        };
        status.title = &ticket.title;
        if repo.is_none() || ticket.dependency_repo() != repo {
            status.reason = "repository_mismatch";
            return status;
        }

        let mut closed_unmerged = false;
        for follow in &ticket.follows {
            if !follow.own || !follow.thread_key.starts_with("github:pr:") {
                continue;
            }
            status.total_prs += 1;
            if let Some(close) = &follow.closed {
                if close.outcome == "merged" {
                    status.merged_prs += 1;
                } else {
                    closed_unmerged = true;
                }
            }
        }
        let end = ticket.ended.as_ref();
        let outcome = end.map(|e| e.outcome.as_str());
        use DependencyState::*;
        (status.state, status.reason) =
            if end.is_some_and(|e| e.by_person_stop) || outcome == Some("stopped") {
                (Failed, "stopped")
            } else if outcome == Some("dropped") {
                (Failed, "dropped")
            } else if closed_unmerged || outcome == Some("closed") {
                (Failed, "closed_without_merge")
            } else if status.total_prs == 0 {
                (Waiting, "no_owned_pr")
            } else if status.merged_prs < status.total_prs {
                (Waiting, "awaiting_merge")
            } else if has_unread_human_input(ticket) {
                (Waiting, "unread_input")
            } else if !matches!(outcome, Some("merged" | "completed")) {
                (Waiting, "incomplete")
            } else {
                (Satisfied, "merged")
            };
        status
    }

    /// Normal tickets have no gate. Short-circuit on the first unmet prerequisite
    /// when scanning the queue, reserving full progress counts for the dashboard.
    pub fn dependencies_satisfied(&self, ticket_id: &str) -> bool {
        self.prerequisites(ticket_id)
            .all(|p| p.state == DependencyState::Satisfied)
    }

    pub fn dependency_progress(&self, ticket_id: &str) -> DependencyProgress {
        use DependencyState::*;
        let mut progress = DependencyProgress {
            state: Satisfied,
            satisfied: 0,
            total: 0,
        };
        for prerequisite in self.prerequisites(ticket_id) {
            progress.total += 1;
            match prerequisite.state {
                Satisfied => progress.satisfied += 1,
                Failed => progress.state = Failed,
                Waiting if progress.state != Failed => progress.state = Waiting,
                Waiting => {}
            }
        }
        progress
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChildError {
    #[error("A nonempty brief and idempotency key (up to 256 bytes) are required")]
    InvalidRequest,
    #[error("Ticket {0} not found")]
    NotFound(String),
    #[error("All prerequisites must belong to the same known repository")]
    RepositoryMismatch,
    #[error("Idempotency key already used for a different child request")]
    Conflict,
    #[error("{0}")]
    Acceptance(String),
}

const WEB_SOURCE: &str = "web-workspace";

impl Engine {
    /// The only edge insertion operation. All prerequisites must already
    /// exist before the new child gets an ID, so no path can form a cycle.
    pub fn create_child_ticket(
        &mut self,
        parent_id: &str,
        brief: &str,
        mut prerequisite_ids: BTreeSet<String>,
        idempotency_key: &str,
        now: &str,
    ) -> Result<String, ChildError> {
        let brief = brief.trim();
        let key = idempotency_key.trim();
        if brief.is_empty() || key.is_empty() || key.len() > 256 {
            return Err(ChildError::InvalidRequest);
        }
        prerequisite_ids.insert(parent_id.to_owned());
        let ticket = |id: &str| {
            self.state
                .tickets
                .get(id)
                .ok_or_else(|| ChildError::NotFound(id.to_owned()))
        };
        let parent = ticket(parent_id)?;
        let repo = parent
            .dependency_repo()
            .ok_or(ChildError::RepositoryMismatch)?;
        for id in &prerequisite_ids {
            if ticket(id)?.dependency_repo() != Some(repo) {
                return Err(ChildError::RepositoryMismatch);
            }
        }

        // The existing trigger index provides durable, parent-scoped deduplication.
        let external_id = format!("child:{parent_id}:{key}");
        if let Some(origin) = self
            .state
            .external_index
            .get(&format!("{WEB_SOURCE}:{external_id}"))
        {
            let child = self
                .state
                .tickets
                .values()
                .find(|ticket| &ticket.origin_trigger_id == origin);
            if let Some(child) = child
                && self
                    .state
                    .triggers
                    .get(origin)
                    .is_some_and(|trigger| trigger.text == brief)
                && self
                    .state
                    .dependencies
                    .get(&child.id)
                    .is_some_and(|edge| edge.prerequisite_ids == prerequisite_ids)
            {
                return Ok(child.id.clone());
            }
            return Err(ChildError::Conflict);
        }

        let repo = repo.to_owned();
        let target = parent.current_target();
        let trigger = self.web_child_trigger(&repo, brief, external_id, now);
        let trigger_id = trigger.id.clone();
        let thread_key = trigger.thread_key.clone();
        let strength = AdmissionStrength::Explicit;
        if !matches!(
            self.receive_trigger(trigger, strength),
            IntakeDisposition::QueuedForEval { .. }
        ) {
            return Err(ChildError::Conflict);
        }
        // The operator has already accepted this exact brief. Do not run a second evaluation.
        self.state.effects.retain(|effect| {
            !matches!(
                &effect.kind, EffectKind::RunEval { thread_key: key, .. } if key == &thread_key
            )
        });
        let title: String = brief
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(72)
            .collect();
        let child_id = self
            .accept_ticket(
                &trigger_id,
                title,
                Some(repo),
                strength,
                vec![],
                target,
                None,
                now,
            )
            .map_err(ChildError::Acceptance)?;
        self.state.dependencies.insert(
            child_id.clone(),
            TicketDependency {
                child_id: child_id.clone(),
                prerequisite_ids,
                created_at: now.to_owned(),
            },
        );
        Ok(child_id)
    }

    fn web_child_trigger(
        &mut self,
        repo: &str,
        brief: &str,
        external_id: String,
        now: &str,
    ) -> Trigger {
        let (trigger_id, thread_key) = loop {
            let id = self.next_id("web-child");
            let thread = format!("web:repo:{repo}:{id}");
            if !self.state.triggers.contains_key(&id) && !self.state.threads.contains_key(&thread) {
                break (id, thread);
            }
        };
        Trigger {
            id: trigger_id,
            source_id: WEB_SOURCE.into(),
            source_kind: SourceKindId::Slack,
            external_id,
            thread_key: thread_key.clone(),
            actor_id: "web-console".into(),
            actor_is_bot: false,
            addressed_agent: true,
            text: brief.into(),
            reply_to_trigger_id: None,
            inline_target: None,
            reply_channel: Some(ChannelAddress::GenericIm {
                source_id: WEB_SOURCE.into(),
                source_kind: SourceKindId::Slack,
                conversation_id: repo.to_owned(),
                thread_id: Some(thread_key),
            }),
            at: now.into(),
            meta: BTreeMap::from([
                ("origin".into(), WEB_SOURCE.into()),
                ("repo".into(), repo.into()),
            ]),
        }
    }
}
