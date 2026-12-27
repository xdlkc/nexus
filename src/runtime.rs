//! End-to-end `NexusRuntime` control loop coordinating Sources, Gate, Dual-Engine Router,
//! Polymorphic Worker Pool, Outbox delivery, and SQLite persistence.

mod launch;
mod review;

use launch::{WorkerRun, clear_queued_launches, reserve_worker_launch};

use crate::adapters::feishu::{FeishuAdapter, IMPLICIT_TASK_ELIGIBLE};
use crate::adapters::github::GithubAdapter;
use crate::adapters::im_channels::DingtalkAdapter;
use crate::adapters::traits::{ChannelAdapter, SourceAdapter, SourcePollOutput};
use crate::config::NexusConfig;
use crate::core::engine::Engine;
use crate::core::gate::evaluate_gate_strength;
use crate::core::model::{
    AcceptMode, AdmissionStrength, Assignment, AssignmentStatus, ChannelAddress, EffectKind,
    HarnessKind, ReportStatus, SourceKindId, Ticket,
};
use crate::infra::budgets::{Launch, LaunchKind};
use crate::infra::effects::{
    mark_outbox_sent, pop_next_effect_at, record_effect_failure, record_launch_failure,
    retry_github_issue_eval,
};
use crate::infra::shims::provision_agent_workspace_from_config;
use crate::infra::store::SqliteStore;
use crate::router::jev::JevClassifier;
use crate::router::llm::LlmClient;
use crate::router::orchestrator::evaluate_thread_batch;
use crate::workers::dispatcher::{
    WorkerSlots, append_repo_lessons, build_worker_prompt_with_memory, infer_launch_priority,
};
use crate::workers::driver::{
    WorkerExecutionResult, WorkerLaunchContext, run_cli_harness_worker, run_pi_native_worker,
};
use crate::workers::lessons::{CompletedTrajectory, ticket_repo};
use crate::workers::worktree::{
    VerifiedIssuePr, WorktreeGuard, capture_git_status_diff, is_issue_worktree, prepare_worktree,
    review::ReviewTarget, verify_issue_pr,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct IssueDelivery {
    repo: String,
    number: u64,
    gh_bin: PathBuf,
}

/// Summary of work performed during a single `NexusRuntime::tick` cycle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeTickSummary {
    pub polled_triggers: usize,
    pub closed_threads: usize,
    pub evaluated_batches: usize,
    pub launched_assignments: usize,
    pub delivered_outbox_messages: usize,
}

/// Complete Nexus runtime orchestrator parameterized over `JevClassifier` and `LlmClient`
/// so both production HTTP clients and deterministic end-to-end tests share the exact same pipeline.
pub struct NexusRuntime<J, L> {
    pub engine: Arc<Mutex<Engine>>,
    pub store: Arc<SqliteStore>,
    pub config: Arc<Mutex<NexusConfig>>,
    pub slots: WorkerSlots,
    pub jev: J,
    pub llm: L,
}

fn current_assignment<'a>(ticket: &'a Ticket, assignment_id: &str) -> Option<&'a Assignment> {
    ticket
        .latest_assignment()
        .filter(|assignment| ticket.is_open() && assignment.id == assignment_id)
}

fn reporting_assignment<'a>(
    engine: &'a Engine,
    ticket_id: &str,
    assignment_id: &str,
) -> Option<&'a Assignment> {
    let ticket = engine.state.tickets.get(ticket_id)?;
    // Only issue workers are marked Running before their first progress report.
    current_assignment(ticket, assignment_id).filter(|assignment| {
        assignment.status == AssignmentStatus::Running
            || (ticket.github_issue().is_none() && assignment.status == AssignmentStatus::Pending)
    })
}

impl<J, L> NexusRuntime<J, L>
where
    J: JevClassifier,
    L: LlmClient,
{
    pub fn new(
        engine: Arc<Mutex<Engine>>,
        store: Arc<SqliteStore>,
        config: Arc<Mutex<NexusConfig>>,
        jev: J,
        llm: L,
    ) -> anyhow::Result<Self> {
        let max_slots = {
            let cfg = config.lock().unwrap();
            let _ = provision_agent_workspace_from_config(&cfg);
            cfg.max_concurrent_workers
        };
        {
            let mut engine = engine.lock().unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            let stranded = launch::recover_unscheduled_web_assignments(&mut engine, &now);
            if engine.recover_interrupted_issue_assignments(&now) || stranded {
                store.save_engine_state(&engine.state, &now)?;
            }
        }

        Ok(Self {
            engine,
            store,
            config,
            slots: WorkerSlots::new(max_slots),
            jev,
            llm,
        })
    }

    /// Polls configured sources and drains all resulting Effects.
    pub async fn tick(&mut self, now: &str) -> anyhow::Result<RuntimeTickSummary> {
        let mut summary = RuntimeTickSummary::default();
        self.poll_sources(&mut summary, now).await?;
        self.drain_effects(&mut summary, now).await?;
        Ok(summary)
    }

    /// Polls Feishu, DingTalk and GitHub, checkpointing each successful poll independently.
    pub async fn poll_sources(
        &mut self,
        summary: &mut RuntimeTickSummary,
        now: &str,
    ) -> anyhow::Result<()> {
        let (feishu, dingtalk, github, policy, default_accept_mode) = {
            let cfg = self.config.lock().unwrap();
            let eng = self.engine.lock().unwrap();
            let mut g_cfg = cfg.github.clone();
            if g_cfg.gh_bin == Path::new("gh") {
                let abs_state =
                    std::fs::canonicalize(&cfg.state_dir).unwrap_or_else(|_| cfg.state_dir.clone());
                let gh_agent = abs_state.join("worker-bin").join("gh-agent");
                if gh_agent.exists() {
                    g_cfg.gh_bin = gh_agent;
                }
            }
            // Collect all open PR threads followed by active tickets so GithubAdapter polls their merge state!
            for t in eng.state.tickets.values().filter(|t| t.is_open()) {
                for f in &t.follows {
                    if f.closed.is_none()
                        && f.thread_key.starts_with("github:pr:")
                        && !g_cfg.followed_pr_threads.contains(&f.thread_key)
                    {
                        g_cfg.followed_pr_threads.push(f.thread_key.clone());
                    }
                }
            }
            (
                FeishuAdapter::new(cfg.feishu.clone()),
                DingtalkAdapter::new(cfg.dingtalk.clone()),
                GithubAdapter::new(g_cfg),
                cfg.admission_policy(),
                cfg.accept_mode,
            )
        };

        let mut checkpoint = |kind, source_id, poll: SourcePollOutput| -> anyhow::Result<()> {
            let approval_config = {
                let cfg = self.config.lock().unwrap();
                (!poll.triggers.is_empty()
                    && matches!(kind, SourceKindId::Feishu | SourceKindId::Dingtalk)
                    && !cfg.release_risk_policies.is_empty())
                .then(|| cfg.clone())
            };
            // Other writers can change the engine during adapter I/O. Stage from the latest
            // state and keep the lock through commit so none of their changes are lost.
            let mut live = self.engine.lock().unwrap();
            let mut staged = Engine::from_state(live.state.clone());
            let accept_mode = staged.state.accept_mode.unwrap_or(default_accept_mode);
            let polled_triggers = poll.triggers.len();
            let closed_threads = poll.closed_threads.len();

            for mut trig in poll.triggers {
                // Only this checkpoint knows the actual polling adapter. Never
                // authorize a Trigger submitted through the general intake API.
                if let Some(cfg) = &approval_config
                    && crate::sop::approval::intercept_poll(
                        &mut staged,
                        cfg,
                        kind,
                        source_id,
                        &trig,
                        chrono::Utc::now(),
                    )
                {
                    continue;
                }
                trig.meta.remove(crate::adapters::traits::LITERAL_USER_TEXT);
                let is_subscribed_thread = staged
                    .state
                    .threads
                    .get(&trig.thread_key)
                    .is_some_and(|t| !t.subscribed_tickets.is_empty());
                let mut strength = evaluate_gate_strength(
                    &trig.actor_id,
                    trig.actor_is_bot,
                    trig.addressed_agent || is_subscribed_thread,
                    &policy,
                    accept_mode,
                );
                if is_subscribed_thread
                    && !trig.actor_is_bot
                    && strength == AdmissionStrength::NotAdmitted
                {
                    strength = AdmissionStrength::Explicit;
                }
                if let Some(ChannelAddress::FeishuTopic { chat_id, .. }) = &trig.reply_channel
                    && strength == AdmissionStrength::Inferred
                    && !trig.actor_is_bot
                    && policy.allowed_actors.contains(&trig.actor_id)
                    && feishu.config.chat_ids.contains(chat_id)
                {
                    trig.meta
                        .insert(IMPLICIT_TASK_ELIGIBLE.to_owned(), true.into());
                }
                staged.receive_trigger(trig, strength);
            }
            for (thread_key, outcome) in poll.closed_threads {
                staged.thread_closed(&thread_key, &outcome, now);
            }

            let merges = if kind == SourceKindId::Github && closed_threads > 0 {
                crate::infra::retest::new_merges(&live.state, &staged.state)
            } else {
                Vec::new()
            };
            self.store.save_poll_with_merges(
                &staged.state,
                source_id,
                &poll.updated_cursors,
                now,
                &merges,
            )?;
            *live = staged;
            summary.polled_triggers += polled_triggers;
            summary.closed_threads += closed_threads;
            Ok(())
        };

        if !feishu.config.chat_ids.is_empty() || feishu.config.bot_open_id.is_some() {
            let cursor = self
                .store
                .get_cursor(feishu.source_id(), "latest_create_time_ms")?;
            if let Ok(poll) = feishu.poll(cursor.as_deref()).await {
                checkpoint(feishu.source_kind(), feishu.source_id(), poll)?;
            }
        }

        if !dingtalk.config.chat_ids.is_empty() {
            let cursor = self
                .store
                .get_cursor(dingtalk.source_id(), "latest_create_time")?;
            if let Ok(poll) = dingtalk.poll(cursor.as_deref()).await {
                checkpoint(dingtalk.source_kind(), dingtalk.source_id(), poll)?;
            }
        }

        if !github.config.repos.is_empty() || !github.config.followed_pr_threads.is_empty() {
            let cursor = self.store.get_cursor(github.source_id(), "since_iso")?;
            if let Ok(poll) = github.poll(cursor.as_deref()).await {
                checkpoint(github.source_kind(), github.source_id(), poll)?;
            }
        }

        Ok(())
    }

    /// Drains all queued `Effect`s (`RunEval`, `LaunchAssignment`, `DeliverInputs`, `SendOutbox`).
    pub async fn drain_effects(
        &mut self,
        summary: &mut RuntimeTickSummary,
        now: &str,
    ) -> anyhow::Result<()> {
        let now_ms = chrono::DateTime::parse_from_rfc3339(now)
            .map(|time| time.timestamp_millis())
            .unwrap_or_else(|_| chrono::Utc::now().timestamp_millis());
        {
            let (watched_repos, issue_worker) = {
                let cfg = self.config.lock().unwrap();
                (cfg.github.repos.clone(), cfg.github_issue_worker().cloned())
            };
            let mut engine = self.engine.lock().unwrap();
            let restored_eval = engine.recover_queued_github_issues(&watched_repos, now);
            let restored_worker = issue_worker.is_some_and(|target| {
                engine.recover_github_issue_model_failures(&watched_repos, &target, now)
            });
            if restored_eval || restored_worker {
                self.store.save_engine_state(&engine.state, now)?;
            }
        }
        // Guard against unbounded cascades within a single tick
        for _ in 0..32 {
            let next_eff = {
                let mut eng = self.engine.lock().unwrap();
                pop_next_effect_at(&mut eng, now_ms)
            };
            let Some(mut eff) = next_eff else {
                break;
            };

            if let EffectKind::DeliverInputs {
                ticket_id,
                assignment_id,
                input_ids,
            } = &mut eff.kind
            {
                let mut eng = self.engine.lock().unwrap();
                let state = &mut eng.state;
                if let Some(ticket) = state.tickets.get_mut(ticket_id) {
                    if ticket.github_issue().is_some() {
                        if ticket
                            .latest_assignment()
                            .is_some_and(|a| a.status == AssignmentStatus::Running)
                        {
                            state.effects.push(eff);
                            self.store.save_engine_state(state, now)?;
                            break;
                        }
                        eng.resume_issue_for_unread_inputs(ticket_id, now);
                        self.store.save_engine_state(&eng.state, now)?;
                        continue;
                    }
                    // The worker may have finished since the follow-up was queued. Use the
                    // same wake-up as a new message, but only for unread inputs on this attempt.
                    if current_assignment(ticket, assignment_id)
                        .is_some_and(|a| a.status == AssignmentStatus::Ended)
                        && ticket.inputs.iter().any(|input| {
                            input_ids.contains(&input.id)
                                && ticket.is_subscribed_unread_input(input)
                        })
                    {
                        *assignment_id = ticket.push_pending_assignment(&state.worktree_root, now);
                    }
                }
            }

            let mut trajectory = None;
            match &eff.kind {
                EffectKind::RunEval { thread_key, .. } => {
                    let (rules, llm_cfg) = {
                        let cfg = self.config.lock().unwrap();
                        (cfg.proactive_rules.clone(), cfg.router_llm.clone())
                    };
                    // Routing replaces the whole state. Even changes that allocate no IDs,
                    // such as a ticket stop or mode change, invalidate its result.
                    let snapshot = self.engine.lock().unwrap().state.clone();
                    let mut local_eng = Engine::from_state(snapshot.clone());
                    let res = evaluate_thread_batch(
                        &mut local_eng,
                        &self.jev,
                        &self.llm,
                        &llm_cfg,
                        thread_key,
                        &rules,
                        now,
                    )
                    .await;
                    let mut eng = self.engine.lock().unwrap();
                    if eng.state != snapshot {
                        let pending = eng
                            .state
                            .threads
                            .get(thread_key)
                            .is_some_and(|thread| !thread.queued_trigger_ids.is_empty());
                        let scheduled = eng.state.effects.iter().any(|e| e.key == eff.key);
                        if pending && !scheduled {
                            eng.state.effects.push(eff);
                            self.store.save_engine_state(&eng.state, now)?;
                        }
                        continue;
                    }
                    eng.state = local_eng.state;
                    match res {
                        Ok(_) => {
                            summary.evaluated_batches += 1;
                            self.store.save_engine_state(&eng.state, now)?;
                        }
                        Err(e) => {
                            if thread_key.starts_with("github:issue:") {
                                retry_github_issue_eval(&mut eng, eff, e.to_string(), now_ms);
                            } else {
                                record_effect_failure(&mut eng, eff, e.to_string());
                            }
                            self.store.save_engine_state(&eng.state, now)?;
                        }
                    }
                }
                EffectKind::LaunchAssignment {
                    ticket_id,
                    assignment_id,
                }
                | EffectKind::DeliverInputs {
                    ticket_id,
                    assignment_id,
                    ..
                } => {
                    let is_delivery = matches!(eff.kind, EffectKind::DeliverInputs { .. });
                    // A follow-up can target a running worker. A fresh launch must still be pending.
                    let can_launch = |ticket: &Ticket| {
                        current_assignment(ticket, assignment_id).is_some_and(|assignment| {
                            assignment.status == AssignmentStatus::Pending
                                || (is_delivery && assignment.status == AssignmentStatus::Running)
                        })
                    };
                    let launch_prep = {
                        let mut eng = self.engine.lock().unwrap();
                        let state = &mut eng.state;
                        match state.tickets.get_mut(ticket_id) {
                            Some(ticket) if can_launch(ticket) => {
                                let cfg = self.config.lock().unwrap();
                                let web_repo = state
                                    .triggers
                                    .get(&ticket.origin_trigger_id)
                                    .and_then(|trigger| trigger.web_repo())
                                    .map(str::to_owned);
                                if let Some((repo, _)) = ticket.github_issue() {
                                    ticket.repo = Some(repo.to_owned());
                                    if state.accept_mode == Some(AcceptMode::Auto)
                                        && ticket.approved_spec.is_none()
                                        && ticket.assignments.len() == 1
                                        && state
                                            .triggers
                                            .get(&ticket.origin_trigger_id)
                                            .is_some_and(|trigger| trigger.inline_target.is_none())
                                        && let Some(target) = cfg.github_issue_worker()
                                        && let Some(assignment) = ticket.latest_assignment_mut()
                                    {
                                        assignment.target = target.clone();
                                    }
                                } else if let Some(repo) = &web_repo {
                                    ticket.repo = Some(repo.to_owned());
                                } else if ticket.repo.is_none() {
                                    ticket.repo = infer_ticket_repo(ticket, &cfg);
                                }
                                let ticket = &eng.state.tickets[ticket_id];
                                let assign =
                                    ticket.latest_assignment().expect("checked by can_launch");
                                let priority = infer_launch_priority(ticket);
                                let github_issue = ticket.github_issue().map(|(repo, number)| {
                                    let gh_bin = if cfg.github.gh_bin == Path::new("gh") {
                                        cfg.state_dir.join("worker-bin").join("gh-agent")
                                    } else {
                                        cfg.github.gh_bin.clone()
                                    };
                                    let gh_bin = std::fs::canonicalize(&gh_bin).unwrap_or(gh_bin);
                                    IssueDelivery {
                                        repo: repo.to_owned(),
                                        number,
                                        gh_bin,
                                    }
                                });
                                let profile = ticket
                                    .repo
                                    .as_deref()
                                    .map(|repo| cfg.workspace_profile(repo))
                                    .unwrap_or_default();
                                // A dispatch authorizes only its selected checkout, including
                                // for the two roots that have no dependency edges.
                                let required_repo = ticket.repo.as_ref().filter(|_| {
                                    github_issue.is_some()
                                        || (web_repo.is_some()
                                            && !eng.state.dependencies.contains_key(ticket_id))
                                        || ticket.team_dispatch_id.is_some()
                                        || ticket.plan_id.is_some()
                                        || ticket.approved_spec.is_some()
                                        || profile.enabled()
                                });
                                let repo_checkout = if let Some(repo) = required_repo {
                                    cfg.repositories.get(repo).cloned()
                                } else if eng.state.dependencies.contains_key(ticket_id) {
                                    // A child is authorized only for its prerequisites' repository.
                                    ticket
                                        .dependency_repo()
                                        .and_then(|repo| cfg.repositories.get(repo))
                                        .cloned()
                                } else {
                                    ticket
                                        .repo
                                        .as_ref()
                                        .and_then(|r| cfg.repositories.get(r))
                                        .or_else(|| {
                                            cfg.default_repo
                                                .as_ref()
                                                .and_then(|r| cfg.repositories.get(r))
                                        })
                                        .or_else(|| cfg.repositories.get("xdlkc/nexus"))
                                        .or_else(|| cfg.repositories.values().next())
                                        .cloned()
                                };
                                // Never attach lessons to a short alias or a different
                                // repository's fallback checkout.
                                let lesson_repo = ticket_repo(ticket)
                                    .filter(|repo| {
                                        cfg.repositories.get(*repo) == repo_checkout.as_ref()
                                    })
                                    .map(str::to_owned);
                                let reaction_msg_id = ticket
                                    .inputs
                                    .iter()
                                    .rev()
                                    .find_map(|inp| match &inp.kind {
                                        crate::core::model::TicketInputKind::TriggerFanOut {
                                            trigger_id,
                                            ..
                                        } => eng
                                            .state
                                            .triggers
                                            .get(trigger_id)
                                            .filter(|tr| {
                                                tr.source_kind
                                                    == crate::core::model::SourceKindId::Feishu
                                            })
                                            .map(|tr| tr.external_id.clone()),
                                        _ => None,
                                    })
                                    .or_else(|| {
                                        ticket.channels.iter().find_map(|ch| match ch {
                                            crate::core::model::ChannelAddress::FeishuTopic {
                                                reply_to_message_id,
                                                ..
                                            } => Some(reply_to_message_id.clone()),
                                            _ => None,
                                        })
                                    });
                                let dingtalk_reaction_target =
                                    ticket.channels.iter().find_map(|ch| match ch {
                                        crate::core::model::ChannelAddress::GenericIm {
                                            source_kind: crate::core::model::SourceKindId::Dingtalk,
                                            conversation_id,
                                            thread_id: Some(thread_id),
                                            ..
                                        } => {
                                            let msg_id =
                                                thread_id.split('|').next().unwrap_or(thread_id);
                                            Some((conversation_id.clone(), msg_id.to_owned()))
                                        }
                                        _ => None,
                                    });
                                // Full names and short aliases of a checkout share one daily cap.
                                let budget_repo = repo_checkout
                                    .as_ref()
                                    .and_then(|checkout| {
                                        cfg.repositories
                                            .iter()
                                            .find(|(name, path)| {
                                                name.contains('/') && *path == checkout
                                            })
                                            .map(|(name, _)| name)
                                    })
                                    .or(ticket.repo.as_ref())
                                    .cloned();
                                let reply_channel_for_progress = ticket.channels.first().cloned();
                                (
                                    priority,
                                    ticket.short_name.clone(),
                                    ticket.created_at.clone(),
                                    budget_repo,
                                    assign.clone(),
                                    profile,
                                    repo_checkout,
                                    lesson_repo,
                                    required_repo.cloned(),
                                    github_issue,
                                    cfg.state_dir.clone(),
                                    format!("http://{}", cfg.http_addr),
                                    cfg.feishu.clone(),
                                    cfg.dingtalk.clone(),
                                    reaction_msg_id,
                                    dingtalk_reaction_target,
                                    reply_channel_for_progress,
                                )
                            }
                            _ => {
                                self.store.save_engine_state(&eng.state, now)?;
                                continue;
                            }
                        }
                    };

                    let (
                        priority,
                        short_name,
                        ticket_created_at,
                        budget_repo,
                        assign,
                        profile,
                        repo_checkout,
                        lesson_repo,
                        required_repo,
                        github_issue,
                        state_dir,
                        api_url,
                        feishu_cfg_for_reaction,
                        dingtalk_cfg_for_reaction,
                        reaction_msg_id,
                        dingtalk_reaction_target,
                        reply_channel_for_progress,
                    ) = launch_prep;

                    let wt_path = Path::new(&assign.worktree_dir);
                    let worktree_guard = WorktreeGuard::try_acquire(wt_path);
                    if worktree_guard.is_none() || !self.slots.try_acquire(assignment_id, priority)
                    {
                        // Retry after the worktree and a worker slot are both available.
                        let mut eng = self.engine.lock().unwrap();
                        eng.state.effects.push(eff);
                        self.store.save_engine_state(&eng.state, now)?;
                        break;
                    }

                    // Immediately attach an emoji reaction (e.g. `OnIt`) to the Feishu message when processing begins!
                    if let (Some(msg_id), Some(emoji)) = (
                        reaction_msg_id.as_deref(),
                        feishu_cfg_for_reaction
                            .ack_reaction
                            .clone()
                            .filter(|s| !s.trim().is_empty()),
                    ) {
                        let adapter = FeishuAdapter::new(feishu_cfg_for_reaction.clone());
                        let _ = adapter.add_reaction(msg_id, &emoji).await;
                    }

                    // Immediately attach an emoji reaction (e.g. `OK`) to the DingTalk message when processing begins!
                    if let (Some((conv_id, msg_id)), Some(emoji)) = (
                        dingtalk_reaction_target.as_ref(),
                        dingtalk_cfg_for_reaction
                            .ack_reaction
                            .clone()
                            .filter(|s| !s.trim().is_empty()),
                    ) {
                        let adapter = DingtalkAdapter::new(dingtalk_cfg_for_reaction.clone());
                        let _ = adapter.add_reaction(conv_id, msg_id, &emoji).await;
                    }

                    let prepared = (required_repo.is_none()
                        || repo_checkout
                            .as_ref()
                            .is_some_and(|repo| repo.join(".git").exists()))
                        && prepare_worktree(repo_checkout.as_deref(), wt_path, &short_name)
                            .await
                            .is_ok();
                    let branch = format!("agent/{short_name}");
                    let valid_worktree = required_repo.is_some()
                        && prepared
                        && is_issue_worktree(wt_path, repo_checkout.as_deref(), &branch).await;
                    let launch = Launch {
                        ticket_id,
                        assignment_id,
                        ticket_created_at: &ticket_created_at,
                        repo: budget_repo.as_deref(),
                        target: &assign.target,
                        kind: if assign.automatic_continuation {
                            LaunchKind::Continuation
                        } else {
                            LaunchKind::Launch
                        },
                    };
                    let (max_turns, prompt_input_ids, mut prompt);
                    let preflight_error = if valid_worktree && profile.enabled() {
                        profile
                            .run(wt_path, &state_dir, ticket_id, assignment_id, || {
                                let eng = self.engine.lock().unwrap();
                                eng.state.tickets.get(ticket_id).is_some_and(can_launch)
                            })
                            .await
                            .err()
                    } else {
                        None
                    };
                    let completed_trace = |engine: &Engine| {
                        let ticket = engine.state.tickets.get(ticket_id)?;
                        if ticket.repo.as_ref()? != lesson_repo.as_ref()? {
                            return None;
                        }
                        CompletedTrajectory::from_ticket(ticket, assignment_id)
                    };
                    {
                        // A stop or target switch may have arrived during reactions or worktree setup.
                        let mut eng = self.engine.lock().unwrap();
                        let prerequisites_ready = eng.state.dependencies_satisfied(ticket_id);
                        if !eng.state.tickets.get(ticket_id).is_some_and(can_launch) {
                            self.slots.release(assignment_id);
                            self.store.save_engine_state(&eng.state, now)?;
                            continue;
                        }
                        if !prerequisites_ready {
                            // A parent was stopped or received a human follow-up during setup.
                            self.slots.release(assignment_id);
                            if !eng.state.effects.iter().any(|queued| queued.key == eff.key) {
                                eng.state.effects.push(eff);
                            }
                            self.store.save_engine_state(&eng.state, now)?;
                            continue;
                        }
                        if let Some(repo) = &required_repo {
                            let problem = if valid_worktree {
                                preflight_error
                            } else if eng
                                .state
                                .triggers
                                .get(&eng.state.tickets[ticket_id].origin_trigger_id)
                                .and_then(|trigger| trigger.web_repo())
                                .is_some()
                            {
                                Some(format!(
                                    "无法为 {repo} 准备工作树 {branch}。请检查 repositories 本地 Git 映射和已有工作树，修复后回复重试或重新选择仓库。"
                                ))
                            } else {
                                Some(format!(
                                    "Cannot prepare `{branch}` for `{repo}`. Check the configured checkout and preserved worktree before retrying."
                                ))
                            };
                            if let Some(reason) = problem {
                                let empty_consumed = BTreeSet::new();
                                let _ = eng.record_worker_report_for_inputs(
                                    ticket_id,
                                    ReportStatus::Blocked,
                                    reason,
                                    None,
                                    None,
                                    None,
                                    Some(&empty_consumed),
                                    now,
                                );
                                clear_queued_launches(&mut eng, ticket_id);
                                self.slots.release(assignment_id);
                                self.store.save_engine_state(&eng.state, now)?;
                                // A blocked preflight has only the fixed launch checks.
                                let trace = completed_trace(&eng);
                                drop(eng);
                                if valid_worktree
                                    && let Some(trace) = trace
                                    && trace.record(&self.store, &state_dir).is_err()
                                {
                                    eprintln!("Could not save workspace lessons");
                                }
                                continue;
                            }
                        }
                        // Take inputs and the integration handoff from the same snapshot
                        // as the final merge check, after asynchronous worktree setup.
                        let ticket = &eng.state.tickets[ticket_id];
                        prompt_input_ids = ticket.inputs.iter().map(|inp| inp.id.clone()).collect();
                        prompt = build_worker_prompt_with_memory(
                            ticket,
                            &assign,
                            Some(&eng.state),
                            Some(&state_dir),
                        );
                        match reserve_worker_launch(&self.store, &mut eng, &launch, false) {
                            Ok(Some(turns)) => max_turns = turns,
                            stopped => {
                                self.slots.release(assignment_id);
                                stopped?;
                                continue;
                            }
                        }
                    }

                    if let Some(repo) = &lesson_repo
                        && append_repo_lessons(&mut prompt, &self.store, repo).is_err()
                    {
                        eprintln!("Could not load repository lessons for {assignment_id}");
                    }
                    profile.append_verification(&mut prompt);
                    let (progress_tx, mut progress_rx) =
                        tokio::sync::mpsc::unbounded_channel::<String>();
                    let progress_engine = Arc::clone(&self.engine);
                    let progress_store = Arc::clone(&self.store);
                    let progress_ticket_id = ticket_id.clone();
                    let progress_assignment_id = assignment_id.clone();
                    let progress_feishu_cfg = feishu_cfg_for_reaction;
                    let progress_dingtalk_cfg = dingtalk_cfg_for_reaction;
                    let progress_channel = reply_channel_for_progress;

                    let progress_forwarder = tokio::spawn(async move {
                        let feishu_adapter = FeishuAdapter::new(progress_feishu_cfg);
                        let dingtalk_adapter = DingtalkAdapter::new(progress_dingtalk_cfg);
                        while let Some(note) = progress_rx.recv().await {
                            let ts = chrono::Utc::now().to_rfc3339();
                            {
                                let mut eng = progress_engine.lock().unwrap();
                                if reporting_assignment(
                                    &eng,
                                    &progress_ticket_id,
                                    &progress_assignment_id,
                                )
                                .is_none()
                                {
                                    continue;
                                }
                                let _ = eng.record_worker_report(
                                    &progress_ticket_id,
                                    ReportStatus::Progress,
                                    note.clone(),
                                    None,
                                    None,
                                    None,
                                    &ts,
                                );
                                let _ = progress_store.save_engine_state(&eng.state, &ts);
                            }
                            if let Some(ch) = &progress_channel {
                                let msg = crate::core::model::OutboxMessage {
                                    id: format!("prog-{}", chrono::Utc::now().timestamp_millis()),
                                    ticket_id: Some(progress_ticket_id.clone()),
                                    channel: ch.clone(),
                                    purpose: crate::core::model::OutboxPurpose::Attention,
                                    body: note,
                                    status: crate::core::model::OutboxStatus::Pending,
                                    attempts: 0,
                                    last_error: None,
                                    created_at: ts,
                                };
                                if feishu_adapter.can_deliver(ch) {
                                    let _ = feishu_adapter.send_message(&msg).await;
                                } else if dingtalk_adapter.can_deliver(ch) {
                                    let _ = dingtalk_adapter.send_message(&msg).await;
                                }
                            }
                        }
                    });

                    let ctx = WorkerLaunchContext {
                        ticket_id: ticket_id.clone(),
                        assignment_id: assignment_id.clone(),
                        target: assign.target.clone(),
                        worktree_dir: wt_path.to_path_buf(),
                        state_dir: state_dir.clone(),
                        api_url,
                        prompt,
                        max_turns,
                        github_issue: github_issue.is_some(),
                        progress_tx: Some(progress_tx),
                    };

                    let run = self.run_harness(ctx, launch).await;
                    let _ = progress_forwarder.await;
                    self.slots.release(assignment_id);
                    let WorkerRun::Finished(exec_res) = run? else {
                        // Pi ran, but the fallback was denied. The waiting report is final.
                        summary.launched_assignments += 1;
                        continue;
                    };

                    let mut review = None;
                    let (exec_res, continuation) = if let Some(issue) = &github_issue {
                        let mut out = exec_res.unwrap_or_else(|error| WorkerExecutionResult {
                            status: ReportStatus::Failed,
                            summary: format!("Worker could not finish: {error}"),
                            question: None,
                            pull_request_thread_key: None,
                            pull_request_url: None,
                            raw_output: String::new(),
                        });
                        let reported = {
                            let eng = self.engine.lock().unwrap();
                            let Some(current) =
                                reporting_assignment(&eng, ticket_id, assignment_id)
                            else {
                                continue;
                            };
                            current.pending_report.clone()
                        };
                        if let Some(report) = &reported {
                            out.status = report.status;
                            out.summary = report.summary.clone();
                            out.question = report.question.clone();
                            out.pull_request_thread_key = None;
                            out.pull_request_url = report.pull_request_url.clone();
                        }
                        let verified =
                            issue_delivery_problem(wt_path, issue, &branch, &mut out).await;
                        // Only publication failures qualify for an automatic continuation.
                        // A review hold must reach the person on this same assignment.
                        let continuation = match verified {
                            Err(problem) => {
                                out.status = ReportStatus::Blocked;
                                out.question = None;
                                out.summary = format!(
                                    "GitHub issue not delivered: {problem}.\n\n{}",
                                    out.summary
                                );
                                Some(capture_git_status_diff(wt_path).await)
                            }
                            Ok(Some(pr)) if out.status == ReportStatus::Ready => {
                                let reviewer = self.config.lock().unwrap().reviewer.clone();
                                if let Some(config) = reviewer {
                                    let target = ReviewTarget {
                                        assignment_id: assignment_id.clone(),
                                        branch,
                                        checkout: repo_checkout.expect("validated issue checkout"),
                                        dir: wt_path.to_path_buf(),
                                    };
                                    let result = self
                                        .review_issue(
                                            ticket_id,
                                            &target,
                                            issue,
                                            &pr,
                                            &prompt_input_ids,
                                            &config,
                                        )
                                        .await;
                                    review = Some((reported, result));
                                }
                                None
                            }
                            Ok(_) => None,
                        };
                        (Ok(out), continuation)
                    } else {
                        (exec_res, None)
                    };
                    let done_at = chrono::Utc::now().to_rfc3339();
                    let mut eng = self.engine.lock().unwrap();
                    let still_current =
                        reporting_assignment(&eng, ticket_id, assignment_id).is_some();
                    match exec_res {
                        Ok(mut worker_out) => {
                            let continued = still_current
                                && continuation.as_ref().is_some_and(|git_status| {
                                    eng.continue_issue_assignment(
                                        ticket_id,
                                        assignment_id,
                                        &worker_out.summary,
                                        git_status,
                                        &prompt_input_ids,
                                        &done_at,
                                    )
                                });
                            if still_current && !continued {
                                if let Some((reported, result)) = review {
                                    let ticket = eng
                                        .state
                                        .tickets
                                        .get_mut(ticket_id)
                                        .expect("checked by reporting_assignment");
                                    review::finalize(
                                        &self.store,
                                        ticket,
                                        &mut worker_out,
                                        reported,
                                        result,
                                    );
                                }
                                let _ = eng.record_worker_report_for_inputs(
                                    ticket_id,
                                    worker_out.status,
                                    worker_out.summary,
                                    worker_out.question,
                                    worker_out.pull_request_thread_key,
                                    worker_out.pull_request_url,
                                    Some(&prompt_input_ids),
                                    &done_at,
                                );
                                if github_issue.is_some() {
                                    eng.resume_issue_for_unread_inputs(ticket_id, &done_at);
                                }
                            }
                            summary.launched_assignments += 1;
                            self.store.save_engine_state(&eng.state, &done_at)?;
                            if let Ok(cfg) = self.config.lock() {
                                consolidate_memory_file(&cfg, &eng.state);
                            }
                            trajectory = completed_trace(&eng).map(|trace| (trace, state_dir));
                        }
                        Err(e) => {
                            if still_current {
                                let permanent = e.is::<crate::workers::driver::UnavailableCli>();
                                let reason = if permanent {
                                    format!("{e:#}")
                                } else {
                                    format!(
                                        "{} 执行异常，请查看执行步骤",
                                        assign.target.harness.as_str()
                                    )
                                };
                                record_launch_failure(
                                    &mut eng,
                                    eff,
                                    reason,
                                    permanent,
                                    Some(&prompt_input_ids),
                                    &done_at,
                                    now_ms,
                                );
                            }
                            self.store.save_engine_state(&eng.state, &done_at)?;
                        }
                    }
                }
                EffectKind::SendOutbox { outbox_id } => {
                    let msg_opt = {
                        let eng = self.engine.lock().unwrap();
                        eng.state.outbox.get(outbox_id).cloned()
                    };
                    let Some(msg) = msg_opt else {
                        continue;
                    };

                    let (feishu_cfg, dingtalk_cfg, github_cfg) = {
                        let cfg = self.config.lock().unwrap();
                        let mut g_cfg = cfg.github.clone();
                        if g_cfg.gh_bin == Path::new("gh") {
                            let abs_state = std::fs::canonicalize(&cfg.state_dir)
                                .unwrap_or_else(|_| cfg.state_dir.clone());
                            let gh_agent = abs_state.join("worker-bin").join("gh-agent");
                            if gh_agent.exists() {
                                g_cfg.gh_bin = gh_agent;
                            }
                        }
                        (cfg.feishu.clone(), cfg.dingtalk.clone(), g_cfg)
                    };
                    let feishu_adapter = FeishuAdapter::new(feishu_cfg);
                    let dingtalk_adapter = DingtalkAdapter::new(dingtalk_cfg);
                    let github_adapter = GithubAdapter::new(github_cfg);

                    let send_res = if feishu_adapter.can_deliver(&msg.channel) {
                        feishu_adapter.send_message(&msg).await
                    } else if dingtalk_adapter.can_deliver(&msg.channel) {
                        dingtalk_adapter.send_message(&msg).await
                    } else if github_adapter.can_deliver(&msg.channel) {
                        github_adapter.send_message(&msg).await
                    } else {
                        Ok(())
                    };

                    let mut eng = self.engine.lock().unwrap();
                    match send_res {
                        Ok(()) => {
                            mark_outbox_sent(&mut eng, outbox_id);
                            summary.delivered_outbox_messages += 1;
                            self.store.save_engine_state(&eng.state, now)?;
                        }
                        Err(e) => {
                            record_effect_failure(&mut eng, eff, e.to_string());
                            self.store.save_engine_state(&eng.state, now)?;
                        }
                    }
                }
            }
            if let Some((trace, state_dir)) = trajectory {
                // Read the JSONL outside the engine lock. Finish before the next
                // queued assignment assembles its prompt.
                let store = Arc::clone(&self.store);
                let saved =
                    tokio::task::spawn_blocking(move || trace.record(&store, &state_dir)).await;
                if !matches!(saved, Ok(Ok(()))) {
                    eprintln!("Could not save repository lessons");
                }
            }
        }

        Ok(())
    }
}

async fn issue_delivery_problem(
    worktree: &Path,
    issue: &IssueDelivery,
    branch: &str,
    out: &mut WorkerExecutionResult,
) -> Result<Option<VerifiedIssuePr>, &'static str> {
    let reported_url = out.pull_request_url.take();
    let reported_pr = out.pull_request_thread_key.take().is_some() || reported_url.is_some();
    if out.status == ReportStatus::Dropped
        || (out.status == ReportStatus::Waiting
            && out
                .question
                .as_ref()
                .is_some_and(|question| !question.trim().is_empty()))
    {
        return Ok(None);
    }

    let repo = &issue.repo;
    match verify_issue_pr(worktree, &issue.gh_bin, repo, branch, reported_pr).await? {
        Some(pr) => {
            let url = &pr.url;
            if let Some(summary) = out.summary.trim().strip_prefix("Read-only: ")
                && !summary.trim().is_empty()
            {
                out.summary = summary.to_owned();
            }
            if let Some(reported_url) = reported_url.filter(|reported| reported != url) {
                out.summary = out.summary.replace(&reported_url, url);
            }
            if !out.summary.contains(url) {
                out.summary.push_str(&format!("\n\nPR: {url}"));
            }
            out.pull_request_thread_key = Some(format!("github:pr:{repo}#{}", pr.number));
            out.pull_request_url = Some(url.clone());
            if matches!(out.status, ReportStatus::Ready | ReportStatus::Waiting) {
                Ok(Some(pr))
            } else {
                Err("the PR is published, but the worker reported unfinished work")
            }
        }
        None if out.status == ReportStatus::Ready => {
            if let Some(summary) = out.summary.trim().strip_prefix("Read-only: ")
                && !summary.trim().is_empty()
            {
                out.summary = summary.to_owned();
                Ok(None)
            } else {
                Err("no pull request was published and no completed read-only result was reported")
            }
        }
        None => {
            Err("the worker stopped without a finished result or a specific question for a person")
        }
    }
}

/// Infers the target repository (`owner/repo`) for a Ticket from its GitHub channels,
/// subscribed threads, title/inputs text, or `cfg.default_repo`.
pub fn infer_ticket_repo(ticket: &crate::core::model::Ticket, cfg: &NexusConfig) -> Option<String> {
    let channel_repo = ticket.channels.iter().find_map(|ch| match ch {
        crate::core::model::ChannelAddress::GithubIssueComment { repo, .. }
        | crate::core::model::ChannelAddress::GithubReviewReply { repo, .. } => Some(repo.clone()),
        _ => None,
    });
    let sub_repo = ticket.subscriptions.iter().find_map(|sub| {
        let rest = sub
            .strip_prefix("github:issue:")
            .or_else(|| sub.strip_prefix("github:pr:"))?;
        let (repo, _) = rest.split_once('#')?;
        Some(repo.to_owned())
    });
    let combined_lower = format!(
        "{} {}",
        ticket.title,
        ticket
            .inputs
            .iter()
            .map(|inp| format!("{:?}", inp.kind))
            .collect::<Vec<_>>()
            .join(" ")
    )
    .to_lowercase();

    let combined_compact = combined_lower.replace(['-', '_'], "");
    let default_repo_lower = cfg
        .default_repo
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();

    // Order candidate repos so non-default repos are checked before `default_repo`
    // (because prompts often mention "Nexus" as the assistant's own name).
    let mut ordered_repos: Vec<&String> = cfg
        .github
        .repos
        .iter()
        .filter(|r| r.to_lowercase() != default_repo_lower)
        .collect();
    ordered_repos.extend(
        cfg.github
            .repos
            .iter()
            .filter(|r| r.to_lowercase() == default_repo_lower),
    );

    channel_repo
        .or(sub_repo)
        .or_else(|| {
            ordered_repos
                .iter()
                .find(|r| {
                    let full_lower = r.to_lowercase();
                    let short = full_lower.rsplit('/').next().unwrap_or(&full_lower);
                    let short_compact = short.replace(['-', '_'], "");
                    !short.is_empty()
                        && (combined_lower.contains(&full_lower)
                            || combined_lower.contains(short)
                            || (!short_compact.is_empty()
                                && combined_compact.contains(&short_compact)))
                })
                .map(|r| (*r).clone())
        })
        .or_else(|| cfg.default_repo.clone())
        .or_else(|| cfg.github.repos.first().cloned())
}

/// Automatically consolidates completed Ticket milestones and PR links
/// into `<state_dir>/MEMORY.md` so persistent memory stays up to date after every task.
pub fn consolidate_memory_file(cfg: &NexusConfig, state: &crate::core::engine::EngineState) {
    let mem_path = cfg.state_dir.join("MEMORY.md");
    let existing = match std::fs::read_to_string(&mem_path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return, // Never replace unreadable custom notes.
    };
    let mut updated = existing.clone();
    if updated.trim().is_empty() {
        updated = "# Nexus Persistent Memory (MEMORY.md)\n".to_owned();
    }

    let section_header = "## 近期自动沉淀结论与工单交付记录 (Auto-Consolidated Milestones)";
    if !updated.contains(section_header) {
        updated.push_str(&format!("\n{section_header}\n"));
    }

    // Sort tickets chronologically so milestones append in order
    let mut tickets: Vec<_> = state.tickets.values().collect();
    tickets.sort_by(|a, b| a.created_at.cmp(&b.created_at));

    for t in tickets {
        // A plan's deliveries belong to the individual items, not to global chat history.
        if t.plan_id.is_some() {
            continue;
        }
        let marker = format!("**[{}]**", t.id);
        if updated.contains(&marker) {
            continue;
        }
        let Some(last_asg) = t.assignments.last() else {
            continue;
        };
        let Some(rep) = &last_asg.latest_report else {
            continue;
        };
        if rep.status != crate::core::model::ReportStatus::Ready {
            continue;
        }
        let repo_tag = t
            .repo
            .as_deref()
            .or(cfg.default_repo.as_deref())
            .unwrap_or("未指定仓库");
        let summary_one_line = rep
            .summary
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ； ");
        if summary_one_line.is_empty() {
            continue;
        }
        updated.push_str(&format!(
            "- {marker} (`{repo_tag}` · {}): {}\n",
            t.title.replace('\n', " "),
            summary_one_line
        ));
    }

    if updated != existing {
        let _ = std::fs::write(&mem_path, updated);
    }
}
