use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexus::config::NexusConfig;
use nexus::core::briefing::BriefKind;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, EffectKind, ReportStatus, TaskKind, TicketInputKind,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::workers::dispatcher::build_worker_prompt;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T01:00:00Z";
const QUESTION: &str = "保留多久？\nA. 一天\nB. 一周";
const PR: &str = "github:pr:demo/export#7";

fn setup() -> (Engine, String) {
    let mut engine = Engine::new("work");
    engine.receive_trigger(
        serde_json::from_value(json!({
            "id":"origin","source_id":"feishu","source_kind":"feishu","external_id":"1",
            "thread_key":"feishu:topic:chat:1","actor_id":"alice","actor_is_bot":false,
            "addressed_agent":true,"text":"优化导出","at":NOW,
            "reply_channel":{"kind":"feishu_topic", "source_id":"feishu","chat_id":"chat",
                             "root_message_id":"1","reply_to_message_id":"1"}
        }))
        .unwrap(),
        AdmissionStrength::Explicit,
    );
    let id = accept(&mut engine);
    (engine, id)
}

fn accept(engine: &mut Engine) -> String {
    engine
        .accept_ticket(
            "origin",
            "导出进度",
            Some("demo/export".into()),
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            NOW,
        )
        .unwrap()
}

fn app(engine: Engine) -> SharedAppState {
    SharedAppState {
        engine: Arc::new(Mutex::new(engine)),
        config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(
            "test".into(),
        ))),
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
    }
}

async fn request(app: &SharedAppState, id: &str, data: Option<Value>, status: StatusCode) -> Value {
    let req = match data {
        Some(body) => Request::post(format!("/api/tickets/{id}/answer"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => Request::get("/api/overview?toolchain=false").body(Body::empty()),
    };
    let result = build_http_router(app.clone())
        .oneshot(req.unwrap())
        .await
        .unwrap();
    assert_eq!(result.status(), status);
    serde_json::from_slice(&to_bytes(result.into_body(), 128 * 1024).await.unwrap()).unwrap()
}

#[test]
fn brief_ignores_chatter_and_distinguishes_completed_closed_and_merged() {
    for outcome in ["merged", "closed", "completed", "mixed"] {
        let (mut engine, id) = setup();
        let item = |e: &Engine| e.state.tickets[&id].brief_item();
        assert!(item(&engine).is_none());
        engine
            .record_worker_report(
                &id,
                ReportStatus::Progress,
                "starting",
                None,
                None,
                None,
                NOW,
            )
            .unwrap();
        assert!(item(&engine).is_none());
        engine
            .record_worker_report(
                &id,
                ReportStatus::Failed,
                "error",
                Some(" ".into()),
                None,
                None,
                NOW,
            )
            .unwrap();
        assert_eq!(item(&engine).unwrap().kind, BriefKind::Blocked);
        engine
            .record_worker_report(
                &id,
                ReportStatus::Ready,
                "done",
                None,
                (outcome != "completed").then(|| PR.into()),
                None,
                NOW,
            )
            .unwrap();
        if outcome == "completed" {
            assert_eq!(item(&engine).unwrap().kind, BriefKind::Completed);
            continue;
        }
        let review = item(&engine).unwrap();
        assert_eq!(review.kind, BriefKind::Review);
        if outcome == "mixed" {
            let other = "github:pr:demo/export#8";
            engine.bind_pull_request(&id, other, true);
            engine.thread_closed(other, "closed", NOW);
        }
        engine.thread_closed(
            PR,
            if outcome == "closed" {
                "closed"
            } else {
                "merged"
            },
            NOW,
        );
        let updated = item(&engine).unwrap();
        assert_ne!(updated.revision, review.revision);
        assert_eq!(
            updated.kind,
            if outcome == "merged" {
                BriefKind::Merged
            } else {
                BriefKind::Closed
            }
        );
    }
}

#[tokio::test]
async fn answer_is_atomic_and_scoped_to_one_ticket_even_on_a_shared_im_thread() {
    let (mut engine, id) = setup();
    let other = accept(&mut engine);
    engine
        .record_worker_report(
            &id,
            ReportStatus::Waiting,
            "See https://github.com/demo/export/pull/123",
            Some(QUESTION.into()),
            None,
            None,
            NOW,
        )
        .unwrap();
    engine.state.effects.clear();
    let before = engine.state.clone();
    let app = app(engine);
    let overview = request(&app, &id, None, StatusCode::OK).await;
    assert_eq!(before, app.engine.lock().unwrap().state);
    assert!(app.store.load_engine_state().unwrap().is_none());
    let item = &overview["briefing"][&id];
    assert_eq!(item["kind"], "question");
    assert_eq!(item["can_answer"], true);
    assert_eq!(overview["briefing"].as_object().unwrap().len(), 1);
    let body = json!({"revision":item["revision"],"answer":"  A. 一天，删除明细  "});
    let receipt = request(&app, &id, Some(body.clone()), StatusCode::OK).await;
    assert_eq!(
        receipt,
        json!({"ok":true,"ticket_id":id,"revision":item["revision"]})
    );
    let saved = app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(saved, app.engine.lock().unwrap().state);
    assert_eq!(before.tickets[&other], saved.tickets[&other]);
    assert_eq!(before.outbox, saved.outbox);
    assert_eq!(before.triggers, saved.triggers);
    assert_eq!(before.threads, saved.threads);
    assert_eq!(before.approvals, saved.approvals);
    let t = &saved.tickets[&id];
    assert!(t.brief_item().is_none());
    assert_eq!(t.assignments.len(), 2);
    let next = t.latest_assignment().unwrap();
    assert_eq!(next.status, AssignmentStatus::Pending);
    assert_eq!(next.worktree_dir, t.assignments[0].worktree_dir);
    assert_eq!(next.target, t.assignments[0].target);
    assert_eq!(saved.effects.len(), 1);
    assert!(
        matches!(&saved.effects[0].kind, EffectKind::LaunchAssignment{ticket_id,assignment_id}
        if ticket_id==&id && assignment_id==&next.id)
    );
    let input = t.inputs.last().unwrap();
    assert!(input.from_person && t.is_subscribed_unread_input(input));
    assert!(
        matches!(&input.kind,TicketInputKind::QuestionAnswer {question,answer,..}
        if question==QUESTION && answer=="A. 一天，删除明细")
    );
    let prompt = build_worker_prompt(t, next);
    assert!(prompt.contains(QUESTION) && prompt.contains("A. 一天，删除明细"));

    *app.engine.lock().unwrap() = Engine::from_state(saved.clone());
    assert_eq!(
        request(&app, &id, Some(body), StatusCode::OK).await,
        receipt
    );
    request(
        &app,
        &id,
        Some(json!({"revision":item["revision"],"answer":"B"})),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(saved, app.engine.lock().unwrap().state);
}

#[tokio::test]
async fn invalid_stale_and_stopped_questions_never_resume() {
    let (mut engine, id) = setup();
    let ask = |e: &mut Engine, q: &str| {
        e.record_worker_report(
            &id,
            ReportStatus::Waiting,
            "summary",
            Some(q.into()),
            None,
            None,
            NOW,
        )
        .unwrap()
    };
    ask(&mut engine, QUESTION);
    let rev = engine.state.tickets[&id].brief_item().unwrap().revision;
    let app = app(engine);
    for answer in ["  ".to_owned(), "文".repeat(4001)] {
        request(
            &app,
            &id,
            Some(json!({"revision":rev,"answer":answer})),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    ask(
        &mut app.engine.lock().unwrap(),
        "different question at same timestamp",
    );
    request(
        &app,
        &id,
        Some(json!({"revision":rev,"answer":"A"})),
        StatusCode::CONFLICT,
    )
    .await;
    let new = request(&app, &id, None, StatusCode::OK).await;
    let body = json!({"revision":new["briefing"][&id]["revision"], "answer":"B"});
    app.engine
        .lock()
        .unwrap()
        .stop_ticket(&id, "stop", NOW)
        .unwrap();
    request(&app, &id, Some(body), StatusCode::CONFLICT).await;
    let engine = app.engine.lock().unwrap();
    assert_eq!(engine.state.tickets[&id].assignments.len(), 1);
    assert!(engine.state.tickets[&id].brief_item().is_none());
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[test]
fn a_reply_from_im_or_a_running_assignment_disables_the_old_choice() {
    let (mut engine, id) = setup();
    let report = |engine: &mut Engine, status| {
        engine
            .record_worker_report(
                &id,
                status,
                "progress",
                Some(QUESTION.into()),
                None,
                None,
                NOW,
            )
            .unwrap();
        engine.state.tickets[&id].brief_item().unwrap()
    };
    let progress = report(&mut engine, ReportStatus::Progress);
    assert!(!progress.can_answer);
    let waiting = report(&mut engine, ReportStatus::Waiting);
    assert!(waiting.can_answer);
    let mut reply = engine.state.triggers["origin"].clone();
    reply.id = "new".into();
    reply.external_id = "new".into();
    reply.text = "选 A".into();
    engine.receive_trigger(reply, AdmissionStrength::Explicit);
    let before = engine.state.clone();
    assert!(
        engine
            .answer_question(&id, &waiting.revision, "B", NOW)
            .is_err()
    );
    assert_eq!(before, engine.state);
    assert!(engine.state.tickets[&id].brief_item().is_none());
}

#[tokio::test]
async fn failed_answer_save_does_not_publish_input_or_enqueue_work() {
    let (mut engine, id) = setup();
    engine
        .record_worker_report(
            &id,
            ReportStatus::Blocked,
            "blocked",
            Some(QUESTION.into()),
            None,
            None,
            NOW,
        )
        .unwrap();
    let before = engine.state.clone();
    let revision = before.tickets[&id].brief_item().unwrap().revision;
    let dir = std::env::temp_dir().join(format!("nexus-answer-{}", getrandom::u64().unwrap()));
    let db = dir.join("state.db");
    {
        let mut app = app(engine);
        app.store = Arc::new(SqliteStore::open(&db).unwrap());
        app.store.save_engine_state(&before, NOW).unwrap();
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER reject_answer BEFORE UPDATE ON engine_state
            BEGIN SELECT RAISE(ABORT,'rejected'); END;",
        )
        .unwrap();
        let body = json!({"revision":revision,"answer":"继续"});
        request(
            &app,
            &id,
            Some(body.clone()),
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
        assert_eq!(app.engine.lock().unwrap().state, before);
        assert_eq!(app.store.load_engine_state().unwrap().unwrap(), before);
        conn.execute_batch("DROP TRIGGER reject_answer").unwrap();
        request(&app, &id, Some(body), StatusCode::OK).await;
        assert_eq!(
            app.store.load_engine_state().unwrap().unwrap().tickets[&id]
                .assignments
                .len(),
            2
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
