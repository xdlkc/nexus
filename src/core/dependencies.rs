//! Merge gates are derived from the same durable ticket snapshot as the effect queue.
use super::engine::{Engine, EngineState, IntakeDisposition, has_unread_human_input};
use super::model::{
    AdmissionStrength, ChannelAddress, EffectKind, ExecutionTarget, SourceKindId, Ticket, Trigger,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketDependency {
    pub child_id: String,
    pub prerequisite_ids: BTreeSet<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamTask {
    pub brief: String,
    pub preset_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamDispatchRequest {
    pub request_id: String,
    pub repo: String,
    pub specialists: [TeamTask; 2],
    pub integration: TeamTask,
}

impl TeamDispatchRequest {
    pub(crate) fn normalize(&mut self) {
        self.request_id = self.request_id.trim().to_owned();
        self.repo = self.repo.trim().to_owned();
        for task in self.specialists.iter_mut().chain([&mut self.integration]) {
            task.brief = task.brief.trim().to_owned();
            task.preset_id = task.preset_id.trim().to_owned();
        }
    }
}

/// The request is compared before resolving presets, which may change after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatch {
    pub request: TeamDispatchRequest,
    pub specialist_ids: [String; 2],
    pub integration_id: String,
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
    /// Validated identifiers for the launch prompt, never worker-supplied report text.
    #[serde(skip)]
    pub(crate) merged_pr_numbers: Vec<u64>,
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
                let child = self.tickets.get(&edge.child_id);
                let repo = child.and_then(Ticket::dependency_repo);
                // A single PR cannot stand in for both specialists' deliveries.
                let mut team_prs = child
                    .and_then(|t| t.team_dispatch_id.as_ref())
                    .map(|_| BTreeSet::new());
                edge.prerequisite_ids
                    .iter()
                    .map(move |id| self.prerequisite_status(id, repo, team_prs.as_mut()))
            })
    }

    fn prerequisite_status<'a>(
        &'a self,
        id: &'a str,
        repo: Option<&str>,
        mut team_prs: Option<&mut BTreeSet<u64>>,
    ) -> PrerequisiteStatus<'a> {
        let mut status = PrerequisiteStatus {
            ticket_id: id,
            title: "",
            state: DependencyState::Failed,
            reason: "missing_ticket",
            merged_prs: 0,
            total_prs: 0,
            merged_pr_numbers: Vec::new(),
        };
        let Some(ticket) = self.tickets.get(id) else {
            return status;
        };
        status.title = &ticket.title;
        let Some(repo) = repo.filter(|name| ticket.dependency_repo() == Some(*name)) else {
            status.reason = "repository_mismatch";
            return status;
        };

        let mut closed_unmerged = false;
        for follow in &ticket.follows {
            if !follow.own {
                continue;
            }
            let Some(key) = follow.thread_key.strip_prefix("github:pr:") else {
                continue;
            };
            status.total_prs += 1;
            let merged = follow
                .closed
                .as_ref()
                .is_some_and(|c| c.outcome == "merged");
            if let Some(seen) = &mut team_prs {
                let Some((name, number)) = key.split_once('#') else {
                    status.reason = "invalid_pr";
                    return status;
                };
                if !name.eq_ignore_ascii_case(repo) {
                    status.reason = "repository_mismatch";
                    return status;
                }
                let Some(number) = number.parse::<u64>().ok().filter(|n| *n > 0) else {
                    status.reason = "invalid_pr";
                    return status;
                };
                if !seen.insert(number) {
                    status.reason = "duplicate_pr";
                    return status;
                }
                if merged {
                    status.merged_pr_numbers.push(number);
                }
            }
            if merged {
                status.merged_prs += 1;
            } else if follow.closed.is_some() {
                closed_unmerged = true;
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
    /// All prerequisites must exist before the child gets an ID, so no path can form a cycle.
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

        self.accept_web_ticket(
            repo.to_owned(),
            brief,
            external_id,
            parent.current_target(),
            prerequisite_ids,
            now,
        )
    }

    /// Called on an unpublished snapshot after checking the request ID and resolving
    /// all three presets. The join is a normal queued child with two existing parents.
    pub(crate) fn stage_team_dispatch(
        &mut self,
        request: TeamDispatchRequest,
        [first, second, integration]: [ExecutionTarget; 3],
        now: &str,
    ) -> Result<(), ChildError> {
        let mut accept = |role: &str, task: &TeamTask, target, prerequisites| {
            self.accept_web_ticket(
                request.repo.clone(),
                &task.brief,
                format!("team:{}:{role}", request.request_id),
                target,
                prerequisites,
                now,
            )
        };
        let specialist_ids = [
            accept("first", &request.specialists[0], first, BTreeSet::new())?,
            accept("second", &request.specialists[1], second, BTreeSet::new())?,
        ];
        let integration_id = accept(
            "integration",
            &request.integration,
            integration,
            BTreeSet::from(specialist_ids.clone()),
        )?;
        for id in specialist_ids.iter().chain([&integration_id]) {
            self.state
                .tickets
                .get_mut(id)
                .expect("just accepted")
                .team_dispatch_id = Some(request.request_id.clone());
        }
        self.state.team_dispatches.insert(
            request.request_id.clone(),
            TeamDispatch {
                request,
                specialist_ids,
                integration_id,
            },
        );
        Ok(())
    }

    pub(super) fn accept_web_ticket(
        &mut self,
        repo: String,
        brief: &str,
        external_id: String,
        target: ExecutionTarget,
        prerequisite_ids: BTreeSet<String>,
        now: &str,
    ) -> Result<String, ChildError> {
        let trigger = self.web_ticket_trigger(&repo, brief, external_id, now);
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
        let ticket_id = self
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
        if !prerequisite_ids.is_empty() {
            self.state.dependencies.insert(
                ticket_id.clone(),
                TicketDependency {
                    child_id: ticket_id.clone(),
                    prerequisite_ids,
                    created_at: now.to_owned(),
                },
            );
        }
        Ok(ticket_id)
    }

    fn web_ticket_trigger(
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
