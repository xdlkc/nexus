use nexus::adapters::github::parse_github_issue_comments_json;
use nexus::adapters::im_channels::parse_dingtalk_messages_json;
use nexus::config::NexusConfig;
use nexus::core::engine::{Engine, EngineState};
use nexus::core::model::{
    AcceptMode, AdmissionStrength, ChannelAddress, DecisionOutcome, EffectKind, HarnessKind,
    PartialExecutionTarget, ReportStatus, SourceKindId, TaskKind, Trigger,
};
use nexus::core::signals::SignalStatus;
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev::{ClassifierAnswer, ClassifierContext, ClassifierResult, JevClassifier};
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse};
use nexus::router::orchestrator::evaluate_thread_batch;
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use nexus::workers::dispatcher::{WorkerSlots, build_worker_prompt_with_memory};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const NOW: &str = "2026-11-18T04:00:00Z";
const THREAD: &str = "feishu:topic:room:root";
const REPO: &str = "org/widget";

enum Jev {
    Match,
    Injection,
    Chatter,
}

impl JevClassifier for Jev {
    async fn classify(&self, _: &ClassifierContext) -> anyhow::Result<ClassifierResult> {
        let score = |hit| ClassifierAnswer::Bool {
            probability: if hit { 0.99 } else { 0.01 },
        };
        Ok(ClassifierResult {
            model: "local".into(),
            answers: [
                (
                    "injection_risk".into(),
                    score(matches!(self, Jev::Injection)),
                ),
                (
                    "rule_bug_repro_fix".into(),
                    score(!matches!(self, Jev::Chatter)),
                ),
            ]
            .into(),
        })
    }
}

struct NoRouter;
impl LlmClient for NoRouter {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        panic!("Observe must never invoke the router")
    }
}

struct ReviewedWorker;
impl LlmClient for ReviewedWorker {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        let prompt = &request.messages[1].content;
        assert!(prompt.contains("Approved Specification"));
        assert!(prompt.contains("Two requests produce one file"));
        Ok(LlmCompletionResponse {
            content: "Verified export".into(),
            tool_calls: vec![],
        })
    }
}

fn message(id: &str, actor: &str, text: &str) -> Trigger {
    Trigger {
        id: id.into(),
        external_id: id.into(),
        source_id: "feishu-main".into(),
        source_kind: SourceKindId::Feishu,
        thread_key: THREAD.into(),
        actor_id: actor.into(),
        actor_is_bot: false,
        addressed_agent: false,
        text: text.into(),
        at: NOW.into(),
        reply_channel: Some(ChannelAddress::FeishuTopic {
            source_id: "feishu-main".into(),
            chat_id: "room".into(),
            root_message_id: "root".into(),
            reply_to_message_id: id.into(),
        }),
        reply_to_trigger_id: None,
        inline_target: None,
        meta: Default::default(),
    }
}

async fn evaluate(engine: &mut Engine, cfg: &NexusConfig, jev: Jev) -> String {
    let EffectKind::RunEval { thread_key, .. } = engine.state.effects.remove(0).kind else {
        panic!("expected queued evaluation")
    };
    evaluate_thread_batch(
        engine,
        &jev,
        &NoRouter,
        &cfg.router_llm,
        &thread_key,
        &cfg.proactive_rules,
        NOW,
    )
    .await
    .unwrap();
    engine.state.threads[&thread_key]
        .decision_ids
        .last()
        .unwrap()
        .clone()
}

fn approval() -> Value {
    json!({
        "action": "approve", "repo": REPO, "assumptions_confirmed": true,
        "spec": {
            "goal": "  Prevent duplicate exports  ",
            "assumptions": ["Clients reuse the request ID"],
            "acceptance_criteria": ["Two requests produce one file", "A different ID creates a new file"],
            "non_goals": ["Change the export format"]
        }
    })
}

struct Inbox {
    app: SharedAppState,
    id: String,
    url: String,
    client: Client,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Inbox {
    async fn rejects_change(&self, change: impl FnOnce(&mut Engine)) {
        let before = self.state();
        change(&mut self.app.engine.lock().unwrap());
        let changed = self.state();
        self.resolve(approval(), StatusCode::CONFLICT).await;
        assert_eq!(self.state(), changed);
        self.app.engine.lock().unwrap().state = before;
    }

    async fn new(jev: Jev) -> Self {
        Self::with_store(jev, SqliteStore::open_in_memory().unwrap()).await
    }

    async fn with_store(jev: Jev, store: SqliteStore) -> Self {
        Self::from_triggers(
            jev,
            store,
            vec![
                message("a", "alice", "Duplicate exports"),
                message("b", "bob", "After a retry"),
            ],
        )
        .await
    }

    async fn from_triggers(jev: Jev, store: SqliteStore, messages: Vec<Trigger>) -> Self {
        let mut cfg = NexusConfig::default_with_state_dir(std::env::temp_dir());
        cfg.accept_mode = AcceptMode::Observe;
        cfg.feishu.chat_ids.push("room".into());
        cfg.dingtalk.chat_ids.push("room".into());
        cfg.github.repos.push(REPO.into());
        cfg.repositories
            .insert(REPO.into(), std::env::current_dir().unwrap());
        cfg.proactive_rules[0].default_target = Some(TaskKind::DeepRefactor.default_target());
        let mut engine = Engine::new("test");
        for message in messages {
            engine.receive_trigger(message, AdmissionStrength::Inferred);
        }
        let id = evaluate(&mut engine, &cfg, jev).await;
        store.save_engine_state(&engine.state, NOW).unwrap();
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(Engine::from_state(
                store.load_engine_state().unwrap().unwrap(),
            ))),
            store: Arc::new(store),
            config: Arc::new(Mutex::new(cfg)),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/signals", listener.local_addr().unwrap());
        let router = build_http_router(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            app,
            id,
            url,
            client: Client::builder().no_proxy().build().unwrap(),
            server,
        }
    }

    fn state(&self) -> EngineState {
        self.app.engine.lock().unwrap().state.clone()
    }

    fn config(&self) -> std::sync::MutexGuard<'_, NexusConfig> {
        self.app.config.lock().unwrap()
    }

    async fn list(&self) -> Value {
        self.client
            .get(&self.url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn resolve(&self, payload: Value, expected: StatusCode) -> Value {
        let response = self
            .client
            .post(format!("{}/{}/resolve", self.url, self.id))
            .json(&payload)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: Value = response.json().await.unwrap();
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["ok"], expected.is_success());
        body
    }
}

#[tokio::test]
async fn observe_signal_never_launches_before_approval() {
    let inbox = Inbox::new(Jev::Match).await;
    let state = inbox.state();
    let signal = &state.signals[&inbox.id];
    assert_eq!(signal.status, SignalStatus::Pending);
    assert_eq!(signal.trigger_ids, ["a", "b"]);
    assert_eq!(signal.matched_rule_ids, ["bug_repro_fix"]);
    assert_eq!(signal.source_id, "feishu-main");
    let decision = &state.decisions[&inbox.id];
    assert_eq!(decision.outcome, DecisionOutcome::Ignore);
    assert_eq!(decision.target.as_ref(), Some(&signal.suggested_target));
    assert!(state.tickets.is_empty() && state.effects.is_empty() && state.outbox.is_empty());
    let list = inbox.list().await;
    assert_eq!(list["signals"][0]["status"], "pending");
    assert_eq!(list["signals"][0]["conversation"][0]["actor_id"], "alice");
    assert_eq!(
        list["signals"][0]["conversation"][1]["text"],
        "After a retry"
    );
    assert_eq!(list["repositories"], json!([REPO]));
    let mut legacy = json!(state);
    legacy.as_object_mut().unwrap().remove("signals");
    let restored: EngineState = serde_json::from_value(legacy).unwrap();
    assert!(restored.signals.is_empty());
}

#[tokio::test]
async fn injection_drop_cannot_be_promoted() {
    for jev in [Jev::Injection, Jev::Chatter] {
        let inbox = Inbox::new(jev).await;
        let before = inbox.state();
        assert!(before.signals.is_empty());
        assert!(before.decisions.contains_key(&inbox.id));
        inbox.resolve(approval(), StatusCode::NOT_FOUND).await;
        assert_eq!(inbox.state(), before);
    }
}

#[tokio::test]
async fn tier_two_ignores_with_matching_rules_are_not_observe_signals() {
    struct NoDecision;
    impl LlmClient for NoDecision {
        async fn complete(
            &self,
            _: &LlmCompletionRequest,
        ) -> anyhow::Result<LlmCompletionResponse> {
            Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: vec![],
            })
        }
    }

    let cfg = NexusConfig::default_with_state_dir(std::env::temp_dir());
    for (mode, strength) in [
        (AcceptMode::Observe, AdmissionStrength::Explicit),
        (AcceptMode::Auto, AdmissionStrength::Inferred),
    ] {
        let mut engine = Engine::new("test");
        engine.state.accept_mode = Some(mode);
        let mut trigger = message("a", "alice", "Duplicate exports");
        trigger.addressed_agent = strength == AdmissionStrength::Explicit;
        engine.receive_trigger(trigger, strength);
        evaluate_thread_batch(
            &mut engine,
            &Jev::Match,
            &NoDecision,
            &cfg.router_llm,
            THREAD,
            &cfg.proactive_rules,
            NOW,
        )
        .await
        .unwrap();
        let decision = engine.state.decisions.values().next().unwrap();
        assert_eq!(decision.outcome, DecisionOutcome::Ignore);
        assert_eq!(decision.would_accept_rule_ids, ["bug_repro_fix"]);
        assert!(engine.state.signals.is_empty());
    }
}

#[tokio::test]
async fn dingtalk_and_github_signals_require_the_original_source_scope() {
    let (messages, _) = parse_dingtalk_messages_json(
        &Default::default(),
        "room",
        &json!({"messages": [{"openMessageId": "dt-1", "createTime": NOW,
            "senderId": "alice", "text": "Duplicate exports"}]}),
        None,
    );
    let dt =
        Inbox::from_triggers(Jev::Match, SqliteStore::open_in_memory().unwrap(), messages).await;
    assert_eq!(dt.list().await["signals"][0]["source_kind"], "dingtalk");
    dt.config().dingtalk.chat_ids.clear();
    dt.resolve(approval(), StatusCode::CONFLICT).await;
    dt.config().dingtalk.chat_ids.push("room".into());
    dt.resolve(approval(), StatusCode::OK).await;

    let (messages, _) = parse_github_issue_comments_json(
        &Default::default(),
        REPO,
        &json!([{"id": 23, "updated_at": NOW, "user": {"login": "ci-bot", "type":"Bot"},
            "issue_url": "/issues/42", "body": "Export test failed"}]),
        None,
    );
    let gh =
        Inbox::from_triggers(Jev::Match, SqliteStore::open_in_memory().unwrap(), messages).await;
    assert_eq!(gh.list().await["signals"][0]["source_repo"], REPO);
    gh.config()
        .repositories
        .insert("org/other".into(), ".".into());
    let mut wrong_repo = approval();
    wrong_repo["repo"] = json!("org/other");
    gh.resolve(wrong_repo, StatusCode::BAD_REQUEST).await;
    gh.config().allowed_bots.clear();
    gh.resolve(approval(), StatusCode::CONFLICT).await;
    gh.config().allowed_bots.insert("ci-bot".into());
    gh.resolve(approval(), StatusCode::OK).await;
    assert_eq!(gh.state().outbox.len(), 1);
}

#[tokio::test]
async fn approval_creates_one_ticket_and_mandate() {
    let inbox = Inbox::new(Jev::Match).await;
    let before = inbox.state();
    let (first, second) = tokio::join!(
        inbox.resolve(approval(), StatusCode::OK),
        inbox.resolve(approval(), StatusCode::OK)
    );
    assert_eq!(first, second);
    let id = first["ticket_id"].as_str().unwrap();
    let state = inbox.state();
    assert_eq!(state.tickets.len(), 1);
    let ticket = &state.tickets[id];
    assert_eq!(ticket.repo.as_deref(), Some(REPO));
    assert_eq!(ticket.title, "Prevent duplicate exports");
    assert_eq!(ticket.origin_trigger_id, "b");
    assert_eq!(ticket.mandate.source_id, "feishu-main");
    assert_eq!(ticket.mandate.sender_id, "bob");
    assert_eq!(ticket.mandate.strength, AdmissionStrength::Inferred);
    assert_eq!(ticket.mandate.matched_rule_ids, ["bug_repro_fix"]);
    assert_eq!(
        ticket.current_target(),
        before.signals[&inbox.id].suggested_target
    );
    assert_eq!(ticket.assignments.len(), 1);
    assert!(state.threads[THREAD].subscribed_tickets.contains(id));
    assert!(state.threads[THREAD].queued_trigger_ids.is_empty());
    assert_eq!(state.effects.len(), 1);
    assert!(
        matches!(&state.effects[0].kind, EffectKind::LaunchAssignment {ticket_id, ..} if ticket_id == id)
    );
    assert_eq!(state.decisions[&inbox.id], before.decisions[&inbox.id]);
    assert_eq!(state.decisions.len(), 2);
    let accepted = &state.decisions[state.threads[THREAD].decision_ids.last().unwrap()];
    assert_eq!(accepted.trigger_ids, ["a", "b"]);
    assert_eq!(accepted.ticket_id.as_deref(), Some(id));
    let list = inbox.list().await;
    assert_eq!(list["signals"][0]["status"], "approved");
    assert_eq!(list["signals"][0]["spec"]["goal"], ticket.title);
    inbox.config().repositories.clear();
    assert_eq!(
        inbox
            .resolve(json!({"action":"approve"}), StatusCode::OK)
            .await,
        first
    );
    inbox
        .resolve(json!({"action":"dismiss"}), StatusCode::CONFLICT)
        .await;
    assert_eq!(inbox.state(), state);
    assert_eq!(inbox.app.store.load_engine_state().unwrap().unwrap(), state);
}

#[tokio::test]
async fn stale_signal_cannot_consume_newer_inputs() {
    let inbox = Inbox::new(Jev::Match).await;
    inbox.app.engine.lock().unwrap().receive_trigger(
        message("c", "carol", "More information"),
        AdmissionStrength::Inferred,
    );
    let queued = inbox.state();
    inbox.resolve(approval(), StatusCode::CONFLICT).await;
    assert_eq!(inbox.state(), queued);
    assert_eq!(queued.threads[THREAD].queued_trigger_ids, ["c"]);
    let mut engine = Engine::from_state(queued);
    let cfg = inbox.config().clone();
    evaluate(&mut engine, &cfg, Jev::Chatter).await;
    *inbox.app.engine.lock().unwrap() = engine;
    let drained = inbox.state();
    inbox.resolve(approval(), StatusCode::CONFLICT).await;
    assert_eq!(inbox.state(), drained);
    assert!(inbox.list().await["signals"][0]["blocked_reason"].is_string());
}

#[tokio::test]
async fn approved_spec_survives_target_switch() {
    let inbox = Inbox::new(Jev::Match).await;
    let result = inbox.resolve(approval(), StatusCode::OK).await;
    let id = result["ticket_id"].as_str().unwrap();
    let mut engine = Engine::from_state(inbox.app.store.load_engine_state().unwrap().unwrap());
    engine
        .switch_execution_target(id, TaskKind::HardDebug.default_target(), "handoff", "", NOW)
        .unwrap();
    let ticket = &engine.state.tickets[id];
    assert_eq!(ticket.assignments.len(), 2);
    assert_ne!(ticket.assignments[0].target, ticket.assignments[1].target);
    for assignment in &ticket.assignments {
        let prompt = build_worker_prompt_with_memory(ticket, assignment, Some(&engine.state), None);
        for content in [
            "Approved Specification",
            "Prevent duplicate exports",
            "Clients reuse the request ID",
            "Two requests produce one file",
            "A different ID creates a new file",
            "Change the export format",
        ] {
            assert!(prompt.contains(content), "missing {content}");
        }
    }
}

#[tokio::test]
async fn approved_signal_does_not_fall_back_to_a_different_checkout() {
    let mut trigger = message("a", "alice", "Duplicate exports");
    trigger.reply_channel = None;
    trigger.inline_target = Some(PartialExecutionTarget {
        harness: Some(HarnessKind::PiNative),
        ..Default::default()
    });
    let inbox = Inbox::from_triggers(
        Jev::Match,
        SqliteStore::open_in_memory().unwrap(),
        vec![trigger],
    )
    .await;
    let dir = std::env::temp_dir().join(format!("nexus-signal-repo-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    inbox.app.engine.lock().unwrap().state.worktree_root = dir.display().to_string();
    let result = inbox.resolve(approval(), StatusCode::OK).await;
    {
        let mut cfg = inbox.config();
        cfg.state_dir = dir.clone();
        cfg.feishu.ack_reaction = None;
        cfg.repositories = [("org/fallback".into(), dir.clone())].into();
        cfg.default_repo = Some("org/fallback".into());
    }
    let mut runtime = NexusRuntime {
        config: inbox.app.config.clone(),
        engine: inbox.app.engine.clone(),
        store: inbox.app.store.clone(),
        slots: WorkerSlots::new(1),
        jev: Jev::Match,
        llm: ReviewedWorker,
    };
    let mut summary = RuntimeTickSummary::default();
    runtime.drain_effects(&mut summary, NOW).await.unwrap();
    assert_eq!(summary.launched_assignments, 0);
    let state = inbox.state();
    let ticket = &state.tickets[result["ticket_id"].as_str().unwrap()];
    let assignment = ticket.latest_assignment().unwrap();
    assert_eq!(
        assignment.latest_report.as_ref().unwrap().status,
        ReportStatus::Blocked
    );
    assert!(ticket.inputs.iter().all(|i| !i.read_by_worker));
    assert!(!std::path::Path::new(&assignment.worktree_dir).exists());

    // Supply a local checkout on the expected branch and retry. The existing
    // directory keeps prepare_worktree from attempting to fetch a remote.
    assert!(
        std::process::Command::new("git")
            .args([
                "init",
                "--quiet",
                "-b",
                &format!("agent/{}", ticket.short_name),
                &assignment.worktree_dir
            ])
            .status()
            .unwrap()
            .success()
    );
    inbox
        .config()
        .repositories
        .insert(REPO.into(), assignment.worktree_dir.clone().into());
    inbox
        .app
        .engine
        .lock()
        .unwrap()
        .switch_execution_target(
            &ticket.id,
            ticket.current_target(),
            "checkout restored",
            "",
            NOW,
        )
        .unwrap();
    runtime.drain_effects(&mut summary, NOW).await.unwrap();
    assert_eq!(summary.launched_assignments, 1);
    assert!(
        inbox.state().tickets[&ticket.id]
            .inputs
            .iter()
            .all(|i| i.read_by_worker)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn incomplete_briefs_and_unconfigured_repositories_do_not_mutate_the_signal() {
    let inbox = Inbox::new(Jev::Match).await;
    let before = inbox.state();
    for (field, value) in [
        ("/repo", json!("org/unknown")),
        ("/spec/goal", json!(" \t ")),
        ("/spec/goal", json!("TBD")),
        ("/spec/acceptance_criteria", json!([])),
        ("/spec/acceptance_criteria", json!([" ", "\n"])),
        ("/spec/acceptance_criteria", json!(["待定"])),
        ("/spec/acceptance_criteria", json!(["???"])),
        ("/assumptions_confirmed", json!(false)),
    ] {
        let mut request = approval();
        *request.pointer_mut(field).unwrap() = value;
        inbox.resolve(request, StatusCode::BAD_REQUEST).await;
        assert_eq!(inbox.state(), before);
    }
    // Confirmation is conditional on having outstanding assumptions.
    let mut request = approval();
    request["spec"]["assumptions"] = json!([]);
    request
        .as_object_mut()
        .unwrap()
        .remove("assumptions_confirmed");
    inbox.resolve(request, StatusCode::OK).await;
}

#[tokio::test]
async fn approval_rechecks_the_entire_batch_and_current_thread_ownership() {
    let inbox = Inbox::new(Jev::Match).await;
    // The last actor is still allowed, but the first is no longer admitted.
    inbox.config().allowed_actors.insert("bob".into());
    inbox.resolve(approval(), StatusCode::CONFLICT).await;
    inbox.config().allowed_actors.clear();
    let before = inbox.state();
    inbox
        .rejects_change(|engine| engine.state.accept_mode = Some(AcceptMode::Off))
        .await;
    inbox
        .rejects_change(|engine| {
            engine
                .state
                .threads
                .get_mut(THREAD)
                .unwrap()
                .subscribed_tickets
                .insert("another-ticket".into());
        })
        .await;
    inbox
        .rejects_change(|engine| engine.thread_closed(THREAD, "closed", NOW))
        .await;
    inbox
        .rejects_change(|engine| {
            engine.state.triggers.remove("a");
        })
        .await;
    inbox
        .app
        .engine
        .lock()
        .unwrap()
        .state
        .triggers
        .get_mut("a")
        .unwrap()
        .source_id = "another".into();
    let list = inbox.list().await;
    let conversation = list["signals"][0]["conversation"].as_array().unwrap();
    assert_eq!(conversation.len(), 1);
    assert_eq!(conversation[0]["id"], "b");
    inbox.resolve(approval(), StatusCode::CONFLICT).await;
    assert_eq!(
        inbox.app.store.load_engine_state().unwrap().unwrap(),
        before
    );
}

#[tokio::test]
async fn dismissal_is_terminal_and_never_dispatches() {
    let inbox = Inbox::new(Jev::Match).await;
    for _ in 0..2 {
        inbox
            .resolve(json!({"action":"dismiss"}), StatusCode::OK)
            .await;
    }
    inbox.resolve(approval(), StatusCode::CONFLICT).await;
    let state = inbox.app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(inbox.state(), state);
    assert!(matches!(
        state.signals[&inbox.id].status,
        SignalStatus::Dismissed { .. }
    ));
    assert!(state.tickets.is_empty() && state.effects.is_empty() && state.outbox.is_empty());
}

#[tokio::test]
async fn failed_signal_save_rolls_back_approval_and_dismissal() {
    let dir = std::env::temp_dir().join(format!("nexus-signal-save-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let db = dir.join("state.sqlite");
    let inbox = Inbox::with_store(Jev::Match, SqliteStore::open(&db).unwrap()).await;
    let before = inbox.state();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_save BEFORE UPDATE ON engine_state
         BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
    for request in [approval(), json!({"action":"dismiss"})] {
        inbox
            .resolve(request, StatusCode::INTERNAL_SERVER_ERROR)
            .await;
        assert_eq!(inbox.state(), before);
        assert_eq!(
            inbox.app.store.load_engine_state().unwrap().unwrap(),
            before
        );
    }
    drop(inbox);
    std::fs::remove_dir_all(dir).unwrap();
}
