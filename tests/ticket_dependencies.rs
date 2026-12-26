use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use nexus::config::NexusConfig;
use nexus::core::dependencies::DependencyState::{Failed, Satisfied, Waiting};
use nexus::core::engine::{Engine, EngineState};
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ChannelAddress, EffectKind, OutboxPurpose, ReportStatus,
    SourceKindId, TaskKind, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::effects::pop_next_effect_at;
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::NexusRuntime;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T01:00:00Z";
const REPO: &str = "acme/widget";
const PR1: &str = "github:pr:acme/widget#1";
const PR2: &str = "github:pr:acme/widget#2";
const PR3: &str = "github:pr:acme/widget#3";

fn trigger(id: &str, thread: &str) -> Trigger {
    Trigger {
        id: id.into(),
        source_id: "web-workspace".into(),
        source_kind: SourceKindId::Slack,
        external_id: id.into(),
        thread_key: thread.into(),
        actor_id: "reviewer".into(),
        actor_is_bot: false,
        addressed_agent: true,
        text: id.into(),
        reply_to_trigger_id: None,
        inline_target: None,
        reply_channel: None,
        at: NOW.into(),
        meta: Default::default(),
    }
}

fn parent(engine: &mut Engine, name: &str, repo: &str, pr: Option<&str>) -> String {
    let origin = trigger(name, &format!("web:repo:{repo}:{name}"));
    engine.receive_trigger(origin, AdmissionStrength::Explicit);
    assert!(matches!(
        pop_next_effect_at(engine, 0).unwrap().kind,
        EffectKind::RunEval { .. }
    ));
    let id = engine
        .accept_ticket(
            name,
            name,
            Some(repo.into()),
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            NOW,
        )
        .unwrap();
    assert!(matches!(
        pop_next_effect_at(engine, 0).unwrap().kind,
        EffectKind::LaunchAssignment { .. }
    ));
    engine
        .record_worker_report(
            &id,
            ReportStatus::Ready,
            "Done",
            None,
            pr.map(str::to_owned),
            None,
            NOW,
        )
        .unwrap();
    id
}

fn child(engine: &mut Engine, parent: &str, others: &[&str]) -> String {
    engine
        .create_child_ticket(
            parent,
            "Implement the client",
            others.iter().map(|s| s.to_string()).collect(),
            "once",
            NOW,
        )
        .unwrap()
}

fn assert_launch(engine: &mut Engine, child: &str) {
    let effect = pop_next_effect_at(engine, 0).unwrap();
    assert!(
        matches!(effect.kind, EffectKind::LaunchAssignment { ticket_id, assignment_id }
        if ticket_id == child && assignment_id == engine.state.tickets[child].assignments[0].id)
    );
    assert_eq!(effect.attempts, 0);
}

#[test]
fn child_waits_for_all_parent_merges() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let b = parent(&mut engine, "API", REPO, Some(PR2));
    engine.bind_pull_request(&b, PR3, true);
    engine.bind_pull_request(&a, "github:pr:acme/widget#99", false);
    let id = child(&mut engine, &a, &[&a, &b, &b]);
    let ticket = &engine.state.tickets[&id];
    assert_eq!(ticket.mandate.strength, AdmissionStrength::Explicit);
    assert_eq!(ticket.mandate.source_id, "web-workspace");
    assert_eq!(ticket.repo.as_deref(), Some(REPO));
    assert_eq!(
        ticket.current_target(),
        engine.state.tickets[&a].current_target()
    );
    assert_ne!(
        ticket.origin_thread_key,
        engine.state.tickets[&a].origin_thread_key
    );
    assert_ne!(
        ticket.assignments[0].worktree_dir,
        engine.state.tickets[&a].assignments[0].worktree_dir
    );
    assert_eq!(ticket.assignments[0].status, AssignmentStatus::Pending);
    assert_eq!(
        ticket.subscriptions,
        BTreeSet::from([ticket.origin_thread_key.clone()])
    );
    let thread = &engine.state.threads[&ticket.origin_thread_key];
    assert_eq!(thread.decision_ids.len(), 1);
    assert!(thread.queued_trigger_ids.is_empty());
    assert_eq!(engine.state.effects.len(), 1);
    assert_eq!(engine.state.dependency_progress(&id).total, 2);
    assert!(pop_next_effect_at(&mut engine, 0).is_none());

    engine.thread_closed(PR1, "merged", NOW);
    engine.thread_closed(PR2, "merged", NOW);
    let progress = engine.state.dependency_progress(&id);
    assert_eq!(progress.state, Waiting);
    assert_eq!(progress.satisfied, 1);
    let api = engine
        .state
        .prerequisites(&id)
        .find(|p| p.ticket_id == b)
        .unwrap();
    assert_eq!((api.merged_prs, api.total_prs), (1, 2));
    assert!(pop_next_effect_at(&mut engine, 0).is_none());

    engine.thread_closed(PR3, "merged", NOW);
    assert_eq!(engine.state.dependency_progress(&id).state, Satisfied);
    assert_launch(&mut engine, &id);
    assert!(pop_next_effect_at(&mut engine, 0).is_none());
}

#[test]
fn closed_unmerged_parent_blocks_child() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    engine.bind_pull_request(&a, PR2, true);
    let b = parent(&mut engine, "API", REPO, Some(PR3));
    let id = child(&mut engine, &a, &[&b]);
    engine.thread_closed(PR1, "closed", NOW);
    assert_eq!(engine.state.dependency_progress(&id).state, Failed);
    // The ticket's final outcome alone would lose the earlier unmerged closure.
    engine.thread_closed(PR2, "merged", NOW);
    engine.thread_closed(PR3, "merged", NOW);
    assert_eq!(
        engine.state.tickets[&a].ended.as_ref().unwrap().outcome,
        "merged"
    );
    assert_eq!(engine.state.dependency_progress(&id).state, Failed);
    assert_eq!(
        engine
            .state
            .prerequisites(&id)
            .find(|p| p.ticket_id == a)
            .unwrap()
            .reason,
        "closed_without_merge"
    );
    assert!(pop_next_effect_at(&mut engine, i64::MAX).is_none());
    assert_eq!(engine.state.effects.len(), 1);
}

#[test]
fn unread_parent_review_prevents_release() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let id = child(&mut engine, &a, &[]);
    engine.receive_trigger(trigger("review", PR1), AdmissionStrength::Explicit);
    engine.thread_closed(PR1, "merged", NOW);
    assert_eq!(
        engine.state.prerequisites(&id).next().unwrap().reason,
        "unread_input"
    );
    assert!(matches!(pop_next_effect_at(&mut engine, 0).unwrap().kind,
        EffectKind::LaunchAssignment { ticket_id, .. } if ticket_id == a));
    assert!(pop_next_effect_at(&mut engine, 0).is_none());
    engine
        .record_worker_report(
            &a,
            ReportStatus::Ready,
            "Review addressed",
            None,
            None,
            None,
            NOW,
        )
        .unwrap();
    assert_eq!(
        engine.state.tickets[&a].ended.as_ref().unwrap().outcome,
        "completed"
    );
    assert_launch(&mut engine, &id);
}

#[test]
fn blocked_child_does_not_starve_outbox() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let id = child(&mut engine, &a, &[]);
    let thread = engine.state.tickets[&id].origin_thread_key.clone();
    engine.receive_trigger(trigger("extra", &thread), AdmissionStrength::Explicit);
    assert_eq!(engine.state.effects.len(), 2);
    let pending = engine.state.effects.clone();
    let outbox = engine
        .queue_outbox_message(
            None,
            ChannelAddress::GithubIssueComment {
                source_id: "github".into(),
                repo: REPO.into(),
                number: 8,
            },
            OutboxPurpose::Answer,
            "Unrelated notice",
            NOW,
        )
        .unwrap();
    engine.receive_trigger(
        trigger("unrelated", "new-thread"),
        AdmissionStrength::Explicit,
    );
    assert_eq!(
        pop_next_effect_at(&mut engine, 0).unwrap().kind,
        EffectKind::SendOutbox { outbox_id: outbox }
    );
    assert!(matches!(
        pop_next_effect_at(&mut engine, 0).unwrap().kind,
        EffectKind::RunEval { .. }
    ));
    assert!(pop_next_effect_at(&mut engine, i64::MAX).is_none());
    assert_eq!(engine.state.effects, pending);

    engine.thread_closed(PR1, "merged", NOW);
    assert_launch(&mut engine, &id);
    assert!(matches!(pop_next_effect_at(&mut engine, 0).unwrap().kind,
        EffectKind::DeliverInputs { ticket_id, .. } if ticket_id == id));
}

#[test]
fn dependency_graph_survives_restart() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let mut old = serde_json::to_value(&engine.state).unwrap();
    old.as_object_mut().unwrap().remove("dependencies");
    assert!(
        serde_json::from_value::<EngineState>(old)
            .unwrap()
            .dependencies
            .is_empty()
    );
    let id = child(&mut engine, &a, &[]);
    let grandchild = child(&mut engine, &id, &[]);
    let store = SqliteStore::open_in_memory().unwrap();
    store.save_engine_state(&engine.state, NOW).unwrap();
    let mut restored = Engine::from_state(store.load_engine_state().unwrap().unwrap());
    assert_eq!(child(&mut restored, &a, &[]), id);
    assert_eq!(restored.state, engine.state);
    assert!(pop_next_effect_at(&mut restored, 0).is_none());
    restored.thread_closed(PR1, "merged", NOW);
    assert_launch(&mut restored, &id);
    assert!(pop_next_effect_at(&mut restored, 0).is_none());
    restored
        .record_worker_report(
            &id,
            ReportStatus::Ready,
            "Updated",
            None,
            Some(PR2.into()),
            None,
            NOW,
        )
        .unwrap();
    restored.thread_closed(PR2, "merged", NOW);
    assert_launch(&mut restored, &grandchild);
}

#[test]
fn no_owned_merge_and_terminal_failures_never_release() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Docs", REPO, None);
    let b = parent(&mut engine, "Schema", REPO, Some(PR1));
    let c = parent(&mut engine, "Tool", REPO, Some(PR2));
    let id = child(&mut engine, &a, &[&b, &c]);
    assert_eq!(engine.state.dependency_progress(&id).satisfied, 0);
    engine.stop_ticket(&b, "Cancelled", NOW).unwrap();
    engine
        .record_worker_report(&c, ReportStatus::Dropped, "Obsolete", None, None, None, NOW)
        .unwrap();
    engine.thread_closed(PR1, "merged", NOW);
    engine.thread_closed(PR2, "merged", NOW);
    assert_eq!(
        engine
            .state
            .prerequisites(&id)
            .map(|p| p.reason)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["stopped", "dropped", "no_owned_pr"])
    );
    assert_eq!(engine.state.dependency_progress(&id).state, Failed);
    assert!(pop_next_effect_at(&mut engine, 0).is_none());
    engine.stop_ticket(&id, "Cancel queued child", NOW).unwrap();
    assert!(engine.state.effects.is_empty());
    assert!(engine.state.dependencies.contains_key(&id));
}

fn app(engine: Engine, config: NexusConfig) -> SharedAppState {
    SharedAppState {
        engine: Arc::new(Mutex::new(engine)),
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
        config: Arc::new(Mutex::new(config)),
    }
}

async fn request(
    app: &SharedAppState,
    path: &str,
    body: Option<Value>,
    expected: StatusCode,
) -> Value {
    let request = match body {
        Some(payload) => Request::post(path)
            .header("Content-Type", "application/json")
            .body(Body::from(payload.to_string())),
        None => Request::get(path).body(Body::empty()),
    }
    .unwrap();
    let response = build_http_router(app.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), expected);
    serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn child_api_validates_edges_and_replays_only_identical_requests() {
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let b = parent(&mut engine, "API", REPO, Some(PR2));
    let foreign = parent(&mut engine, "Other", "acme/other", None);
    let unbound = parent(&mut engine, "General", "", None);
    let app = app(engine, NexusConfig::default_with_state_dir("unused".into()));
    let path = format!("/api/tickets/{a}/children");
    let post = |brief: &str, other: &str| {
        Some(json!({
            "brief": brief, "prerequisite_ids": [other], "idempotency_key": "create"
        }))
    };
    let before = app.engine.lock().unwrap().state.clone();
    for invalid in [&foreign, &unbound] {
        request(
            &app,
            &path,
            post("Client", invalid),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    request(
        &app,
        &path,
        post("Client", "missing"),
        StatusCode::NOT_FOUND,
    )
    .await;
    request(&app, &path, post(" ", &b), StatusCode::BAD_REQUEST).await;
    request(
        &app,
        &path,
        Some(json!({"brief":"Client","idempotency_key":""})),
        StatusCode::BAD_REQUEST,
    )
    .await;
    request(
        &app,
        "/api/tickets/missing/dependencies",
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(app.engine.lock().unwrap().state, before);
    assert!(app.store.load_engine_state().unwrap().is_none());

    let created = request(&app, &path, post("Client", &b), StatusCode::OK).await;
    let id = created["child_id"].as_str().unwrap();
    let saved = app.store.load_engine_state().unwrap().unwrap();
    let trace = request(
        &app,
        &format!("/api/worker/trace?ticket_id={id}"),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(trace["steps"], json!([]));
    let replay = request(&app, &path, post("Client", &b), StatusCode::OK).await;
    assert_eq!(created, replay);
    request(&app, &path, post("Modified", &b), StatusCode::CONFLICT).await;
    request(&app, &path, post("Client", id), StatusCode::CONFLICT).await;
    assert_eq!(app.engine.lock().unwrap().state, saved);
    assert_eq!(
        saved.dependencies[id].prerequisite_ids,
        BTreeSet::from([a.clone(), b.clone()])
    );

    app.engine.lock().unwrap().thread_closed(PR1, "merged", NOW);
    let progress = json!({"state":"waiting", "satisfied":1, "total":2});
    for parent_id in [&a, &b] {
        let view = request(
            &app,
            &format!("/api/tickets/{parent_id}/dependencies"),
            None,
            StatusCode::OK,
        )
        .await;
        assert_eq!(view["children"][0]["ticket_id"], id);
        assert_eq!(view["children"][0]["progress"], progress);
        assert!(
            !view["candidate_ids"]
                .as_array()
                .unwrap()
                .contains(&json!(foreign))
        );
    }
    request(
        &app,
        "/api/tickets/stop",
        Some(json!({"ticket_id":b, "reason":"Cancelled"})),
        StatusCode::OK,
    )
    .await;
    let view = request(
        &app,
        &format!("/api/tickets/{id}/dependencies"),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(view["progress"]["state"], "failed");
    assert!(
        view["prerequisites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["ticket_id"] == b && p["reason"] == "stopped")
    );
}

struct LocalWorker;
impl LlmClient for LocalWorker {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "result".into(),
                name: "worker_report".into(),
                arguments: json!({"status":"ready","summary":"Implemented the client"}),
            }],
        })
    }
}

#[cfg(unix)]
#[tokio::test]
async fn polling_unlocks_one_web_worker_with_queued_replies() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("nexus-child-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut cfg = NexusConfig::default_with_state_dir(dir.clone());
    cfg.github.gh_bin = dir.join("mock-gh");
    fs::write(&cfg.github.gh_bin, "#!/bin/sh\ncat \"$0.state\"\n")?;
    fs::set_permissions(&cfg.github.gh_bin, fs::Permissions::from_mode(0o755))?;
    let pr_state = dir.join("mock-gh.state");
    fs::write(&pr_state, r#"{"state":"OPEN"}"#)?;

    let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let app = app(engine, cfg);
    let result = request(
        &app,
        &format!("/api/tickets/{a}/children"),
        Some(json!({"brief":"Client", "idempotency_key":"poll"})),
        StatusCode::OK,
    )
    .await;
    let id = result["child_id"].as_str().unwrap();
    let snapshot = app.store.load_engine_state()?.unwrap();
    let child = &snapshot.tickets[id];
    let worktree = std::path::Path::new(&child.assignments[0].worktree_dir);
    request(
        &app,
        "/api/triggers",
        Some(json!(trigger("And tests", &child.origin_thread_key))),
        StatusCode::OK,
    )
    .await;
    let mut runtime = NexusRuntime::new(
        app.engine,
        app.store,
        app.config,
        HeuristicJevClassifier,
        LocalWorker,
    )?;
    assert_eq!(runtime.tick(NOW).await?.launched_assignments, 0);
    assert!(!worktree.exists());
    fs::write(&pr_state, r#"{"state":"MERGED"}"#)?;
    let tick = runtime.tick(NOW).await?;
    assert_eq!(tick.closed_threads, 1);
    assert_eq!(tick.launched_assignments, 1);
    assert!(worktree.is_dir());
    let saved = runtime.store.load_engine_state()?.unwrap();
    assert!(saved.effects.is_empty());
    assert_eq!(saved.tickets[id].inputs.len(), 2);
    assert!(saved.tickets[id].inputs.iter().all(|i| i.read_by_worker));
    assert_eq!(runtime.tick(NOW).await?.launched_assignments, 0);
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn parent_stop_during_child_setup_prevents_launch() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("nexus-child-stop-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let cfg = NexusConfig::default_with_state_dir(dir.clone());
    let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    engine.thread_closed(PR1, "merged", NOW);
    let id = child(&mut engine, &a, &[]);
    let app = app(engine, cfg);
    let mut runtime = NexusRuntime::new(
        app.engine.clone(),
        app.store,
        app.config,
        HeuristicJevClassifier,
        LocalWorker,
    )?;
    let mut summary = Default::default();
    // Poll the drain through dequeue, up to the asynchronous worktree preparation.
    let (drained, ()) = tokio::join!(biased;
        runtime.drain_effects(&mut summary, NOW),
        async {
            let mut engine = app.engine.lock().unwrap();
            assert!(engine.state.effects.is_empty());
            engine.stop_ticket(&a, "Hold release", NOW).unwrap();
        }
    );
    drained?;
    assert_eq!(summary.launched_assignments, 0);
    assert_eq!(runtime.slots.active_count(), 0);
    let saved = runtime.store.load_engine_state()?.unwrap();
    assert_eq!(saved.dependency_progress(&id).state, Failed);
    assert_eq!(saved.effects.len(), 1);
    assert_eq!(saved.effects[0].attempts, 0);
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn failed_child_checkpoint_leaves_no_launch_or_idempotency_record() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("nexus-child-checkpoint-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("nexus.db");
    let mut engine = Engine::new("work");
    let a = parent(&mut engine, "Schema", REPO, Some(PR1));
    let before = engine.state.clone();
    let mut app = app(engine, NexusConfig::default_with_state_dir(dir.clone()));
    app.store = Arc::new(SqliteStore::open(&path)?);
    app.store.save_engine_state(&before, NOW)?;
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch(
        "CREATE TRIGGER reject_child BEFORE UPDATE ON engine_state
         BEGIN SELECT RAISE(ABORT, 'checkpoint rejected'); END;",
    )?;
    let path = format!("/api/tickets/{a}/children");
    let payload = Some(json!({"brief": "Client", "idempotency_key": "retry"}));
    request(
        &app,
        &path,
        payload.clone(),
        StatusCode::INTERNAL_SERVER_ERROR,
    )
    .await;
    assert_eq!(app.engine.lock().unwrap().state, before);
    assert_eq!(app.store.load_engine_state()?.unwrap(), before);

    db.execute_batch("DROP TRIGGER reject_child")?;
    request(&app, &path, payload, StatusCode::OK).await;
    let saved = app.store.load_engine_state()?.unwrap();
    assert_eq!(saved.dependencies.len(), 1);
    assert_eq!(saved.effects.len(), 1);
    assert_eq!(app.engine.lock().unwrap().state, saved);
    drop(db);
    drop(app);
    fs::remove_dir_all(&dir)?;
    Ok(())
}
