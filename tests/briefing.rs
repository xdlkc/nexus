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
    call(app, id, "answer", data, status).await
}

async fn call(
    app: &SharedAppState,
    id: &str,
    action: &str,
    data: Option<Value>,
    status: StatusCode,
) -> Value {
    let req = match data {
        Some(body) => Request::post(format!("/api/tickets/{id}/{action}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => Request::get("/api/overview?toolchain=false").body(Body::empty()),
    };
    let result = build_http_router(app.clone())
        .oneshot(req.unwrap())
        .await
        .unwrap();
    assert_eq!(result.status(), status);
    if action == "aside" {
        assert_eq!(result.headers()["cache-control"], "no-store");
    }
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
        assert_eq!(updated.can_annotate, outcome == "merged");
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

#[tokio::test]
async fn aside_rejects_unbound_selections_and_never_intakes_a_trigger() {
    let (mut engine, id) = setup();
    let other = accept(&mut engine);
    for (ticket, summary) in [(&id, "已验证重试"), (&other, "另一张工单的客户资料")]
    {
        engine
            .record_worker_report(
                ticket,
                ReportStatus::Waiting,
                summary,
                Some(QUESTION.into()),
                None,
                None,
                NOW,
            )
            .unwrap();
    }
    let before = engine.state.clone();
    let app = app(engine);
    let revision = before.tickets[&id].brief_item().unwrap().revision;
    let base = json!({
        "revision":revision,"source":"summary","quote":"已验证重试","question":"哪些用户？",
        "provider":"anthropic","model":"claude-sonnet-4-6"
    });
    for (field, value, status) in [
        ("quote", json!("另一张工单的客户资料"), StatusCode::CONFLICT),
        (
            "revision",
            json!(before.tickets[&other].brief_item().unwrap().revision),
            StatusCode::CONFLICT,
        ),
        ("source", json!("question"), StatusCode::CONFLICT),
        ("source", json!("trigger"), StatusCode::BAD_REQUEST),
        ("provider", json!("unexpected"), StatusCode::CONFLICT),
        ("model", json!("unexpected"), StatusCode::CONFLICT),
        ("question", json!("   "), StatusCode::BAD_REQUEST),
        ("quote", json!("文".repeat(501)), StatusCode::BAD_REQUEST),
        ("question", json!("文".repeat(501)), StatusCode::BAD_REQUEST),
        (
            "previous",
            json!({"question":"?", "answer":"字".repeat(1001)}),
            StatusCode::BAD_REQUEST,
        ),
        ("tools", json!([]), StatusCode::BAD_REQUEST),
    ] {
        let mut invalid = base.clone();
        invalid[field] = value;
        call(&app, &id, "aside", Some(invalid), status).await;
    }
    call(&app, "missing", "aside", Some(base), StatusCode::NOT_FOUND).await;
    call(
        &app,
        &id,
        "follow-up",
        Some(json!({"revision":revision,"answer":"continue"})),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(before, app.engine.lock().unwrap().state);
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[tokio::test]
async fn confirmed_follow_up_resumes_only_its_report_and_survives_retry() {
    let (mut engine, id) = setup();
    let other = accept(&mut engine);
    engine
        .record_worker_report(&id, ReportStatus::Ready, "已交付", None, None, None, NOW)
        .unwrap();
    engine.state.effects.clear();
    let before = engine.state.clone();
    let app = app(engine);
    let index = request(&app, &id, None, StatusCode::OK).await;
    let item = &index["briefing"][&id];
    assert_eq!(item["can_follow_up"], true);
    assert_eq!(item["can_answer"], false);
    let body = json!({"revision":item["revision"],"answer":"  仅补充复测步骤  "});
    request(&app, &id, Some(body.clone()), StatusCode::CONFLICT).await;
    let receipt = call(&app, &id, "follow-up", Some(body.clone()), StatusCode::OK).await;
    assert_eq!(receipt["revision"], item["revision"]);
    assert_eq!(receipt["ticket_id"], id);
    let saved = app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(before.triggers, saved.triggers);
    assert_eq!(before.threads, saved.threads);
    assert_eq!(before.approvals, saved.approvals);
    assert_eq!(before.outbox, saved.outbox);
    assert_eq!(before.tickets[&other], saved.tickets[&other]);
    let ticket = &saved.tickets[&id];
    let latest = ticket.latest_assignment().unwrap();
    assert!(ticket.is_open());
    assert_eq!(ticket.assignments.len(), 2);
    assert_eq!(latest.worktree_dir, ticket.assignments[0].worktree_dir);
    assert_eq!(latest.status, AssignmentStatus::Pending);
    assert_eq!(saved.effects.len(), 1);
    assert!(
        matches!(&saved.effects[0].kind,EffectKind::LaunchAssignment{ticket_id,assignment_id}
        if ticket_id==&id && assignment_id==&latest.id)
    );
    let input = ticket.inputs.last().unwrap();
    assert!(input.from_person && ticket.is_subscribed_unread_input(input));
    assert!(matches!(&input.kind, TicketInputKind::RouterNote{text} if text=="仅补充复测步骤"));
    assert!(build_worker_prompt(ticket, latest).contains("[Human follow-up]**: 仅补充复测步骤"));
    *app.engine.lock().unwrap() = Engine::from_state(saved.clone());
    assert_eq!(
        call(&app, &id, "follow-up", Some(body), StatusCode::OK).await,
        receipt
    );
    call(
        &app,
        &id,
        "follow-up",
        Some(json!({"revision":item["revision"],"answer":"另一条"})),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(app.engine.lock().unwrap().state, saved);
}

#[tokio::test]
async fn follow_up_rechecks_report_stop_authority_and_unread_input_before_resuming() {
    for change in [
        "report",
        "stopped",
        "policy",
        "unread",
        "interrupted",
        "running",
        "delivery",
    ] {
        let (mut engine, id) = setup();
        engine
            .record_worker_report(
                &id,
                ReportStatus::Ready,
                "待验收",
                None,
                Some(PR.into()),
                None,
                NOW,
            )
            .unwrap();
        let t = engine.state.tickets.get_mut(&id).unwrap();
        let item = t.brief_item().unwrap();
        assert!(item.can_follow_up);
        match change {
            "report" => t
                .latest_assignment_mut()
                .unwrap()
                .latest_report
                .as_mut()
                .unwrap()
                .summary
                .push('！'),
            "stopped" => engine.stop_ticket(&id, "stop", NOW).unwrap(),
            "policy" => engine.state.policy_version = "next".into(),
            "unread" => t.inputs[0].read_by_worker = false,
            "interrupted" => t.latest_assignment_mut().unwrap().interrupted_by_restart = true,
            "running" => t.latest_assignment_mut().unwrap().status = AssignmentStatus::Running,
            "delivery" => t.delivery_error = Some("send failed".into()),
            _ => unreachable!(),
        }
        let before = engine.state.clone();
        let app = app(engine);
        call(
            &app,
            &id,
            "follow-up",
            Some(json!({"revision":item.revision,"answer":"补充"})),
            StatusCode::CONFLICT,
        )
        .await;
        call(
            &app,
            &id,
            "visual-review",
            Some(visual_submission(&item.revision)),
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(app.engine.lock().unwrap().state, before);
        assert!(app.store.load_engine_state().unwrap().is_none());
    }
}

const PREVIEW: &str = "看图提改 · 导出记录\n原图 390 × 844 px，坐标从左上角起算。未附截图，请按编号修改并逐项说明验证结果。\n#1  标题（0, 0）  放大\n#2  重试（389, 843）  右对齐";

fn visual_submission(revision: &str) -> Value {
    json!({
        "revision": revision,
        "preview": PREVIEW,
        "review": {
            "page":"导出记录", "width":390, "height":844,
            "pins":[
                {"target":"标题", "x":0, "y":0, "comment":"放大"},
                {"target":"重试", "x":389, "y":843, "comment":"右对齐"}
            ]
        }
    })
}

#[tokio::test]
async fn visual_review_is_one_persistent_follow_up_even_on_a_shared_topic_and_retry() {
    for pr in [None, Some(PR.to_owned())] {
        let (mut engine, id) = setup();
        let other = accept(&mut engine);
        engine
            .record_worker_report(&id, ReportStatus::Ready, "完成", None, pr, None, NOW)
            .unwrap();
        engine.state.effects.clear();
        let before = engine.state.clone();
        let app = app(engine);
        let overview = request(&app, &id, None, StatusCode::OK).await;
        let item = &overview["briefing"][&id];
        assert_eq!(item["can_annotate"], true);
        let body = visual_submission(item["revision"].as_str().unwrap());
        let post = |data, status| call(&app, &id, "visual-review", Some(data), status);
        let receipt = post(body.clone(), StatusCode::OK).await;
        assert_eq!(
            receipt,
            json!({"ok":true,"ticket_id":id,"revision":item["revision"]})
        );
        let saved = app.store.load_engine_state().unwrap().unwrap();
        assert_eq!(saved, app.engine.lock().unwrap().state);
        assert_eq!(saved.tickets[&other], before.tickets[&other]);
        assert_eq!(saved.threads, before.threads);
        assert_eq!(saved.triggers, before.triggers);
        assert_eq!(saved.approvals, before.approvals);
        assert_eq!(saved.outbox, before.outbox);
        assert_eq!(saved.effects.len(), 1);
        let t = &saved.tickets[&id];
        assert!(t.is_open());
        assert_eq!(t.assignments.len(), 2);
        assert_eq!(t.inputs.len(), before.tickets[&id].inputs.len() + 1);
        let input = t.inputs.last().unwrap();
        assert!(input.id.starts_with(&format!("follow-up:visual:{id}:")));
        assert!(input.from_person && t.is_subscribed_unread_input(input));
        assert!(matches!(&input.kind, TicketInputKind::RouterNote{text} if text==PREVIEW));
        let prompt = build_worker_prompt(t, t.latest_assignment().unwrap());
        assert_eq!(prompt.matches(PREVIEW).count(), 1);
        *app.engine.lock().unwrap() = Engine::from_state(saved.clone());
        assert_eq!(post(body.clone(), StatusCode::OK).await, receipt);
        let mut changed = body;
        changed["review"]["pins"][1]["comment"] = json!("居中");
        changed["preview"] = json!(PREVIEW.replace("右对齐", "居中"));
        post(changed, StatusCode::CONFLICT).await;
        call(
            &app,
            &id,
            "follow-up",
            Some(json!({"revision":item["revision"], "answer":PREVIEW})),
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(app.engine.lock().unwrap().state, saved);
    }
}

#[tokio::test]
async fn visual_review_denies_bad_anchor_hidden_text_media_and_non_deliveries() {
    for status in [
        ReportStatus::Ready,
        ReportStatus::Blocked,
        ReportStatus::Waiting,
    ] {
        let (mut engine, id) = setup();
        let question = (status == ReportStatus::Waiting).then(|| QUESTION.into());
        engine
            .record_worker_report(&id, status, "汇报", question, None, None, NOW)
            .unwrap();
        let before = engine.state.clone();
        let app = app(engine);
        let overview = request(&app, &id, None, StatusCode::OK).await;
        let item = &overview["briefing"][&id];
        assert_eq!(item["can_annotate"], status == ReportStatus::Ready);
        let body = visual_submission(item["revision"].as_str().unwrap());
        for (pointer, value) in [
            ("/review/pins/1/x", json!(390)),
            ("/review/pins/1/comment", json!("未预览的文字")),
            ("/preview", json!("其他文字")),
            ("/review/pins", json!([])),
        ] {
            let mut invalid = body.clone();
            *invalid.pointer_mut(pointer).unwrap() = value;
            call(
                &app,
                &id,
                "visual-review",
                Some(invalid),
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
        let mut media = body.clone();
        media["review"]["pins"][0]["image"] = json!("data:image/png;base64,...");
        let raw = Request::post(format!("/api/tickets/{id}/visual-review"))
            .header("content-type", "application/json")
            .body(Body::from(media.to_string()))
            .unwrap();
        assert_eq!(
            build_http_router(app.clone())
                .oneshot(raw)
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        if status != ReportStatus::Ready {
            call(&app, &id, "visual-review", Some(body), StatusCode::CONFLICT).await;
        }
        assert_eq!(app.engine.lock().unwrap().state, before);
        assert!(app.store.load_engine_state().unwrap().is_none());
    }
}

#[tokio::test]
async fn a_report_with_an_outstanding_question_cannot_take_visual_feedback() {
    // A ready report without a PR can already be closed, even with a question.
    let (mut engine, id) = setup();
    engine
        .record_worker_report(
            &id,
            ReportStatus::Ready,
            "已实现",
            Some(QUESTION.into()),
            None,
            None,
            NOW,
        )
        .unwrap();
    let item = engine.state.tickets[&id].brief_item().unwrap();
    assert!(!item.can_annotate);
    let app = app(engine);
    call(
        &app,
        &id,
        "visual-review",
        Some(visual_submission(&item.revision)),
        StatusCode::CONFLICT,
    )
    .await;
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[test]
fn first_delivery_creates_neutral_memory_and_preserves_custom_notes() {
    let (mut engine, id) = setup();
    engine
        .record_worker_report(&id, ReportStatus::Ready, "delivered", None, None, None, NOW)
        .unwrap();
    let dir = std::env::temp_dir().join(format!("nexus-memory-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let config = NexusConfig::default_with_state_dir(dir.clone());
    let path = dir.join("MEMORY.md");
    for notes in ["", "# My own notes\n\nKeep this line.\n"] {
        std::fs::write(&path, notes).unwrap();
        for _ in 0..2 {
            nexus::runtime::consolidate_memory_file(&config, &engine.state);
        }
        let memory = std::fs::read_to_string(&path).unwrap();
        let header = memory.split_once("## 近期").unwrap().0;
        assert_eq!(
            header.trim(),
            if notes.is_empty() {
                "# Nexus Persistent Memory (MEMORY.md)"
            } else {
                notes.trim()
            }
        );
        assert_eq!(memory.matches("delivered").count(), 1);
        assert!(memory.contains("demo/export"));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn overview_revalidates_the_full_snapshot_and_delivers_new_reports() {
    async fn get(app: &SharedAppState, condition: Option<&str>) -> axum::response::Response {
        let mut request = Request::get("/api/overview?toolchain=false");
        if let Some(tag) = condition {
            request = request.header("If-None-Match", tag);
        }
        build_http_router(app.clone())
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    let (engine, id) = setup();
    let app = app(engine);
    let initial = get(&app, None).await;
    assert_eq!(initial.status(), StatusCode::OK);
    let tag = initial.headers()["etag"].to_str().unwrap();
    assert!(tag.starts_with('"') && tag.ends_with('"'));
    for condition in [tag, &format!(r#""old", W/{tag}"#), "*"] {
        let cached = get(&app, Some(condition)).await;
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(cached.headers()["etag"], tag);
        assert_eq!(cached.headers()["cache-control"], "no-store");
        assert!(to_bytes(cached.into_body(), 0).await.unwrap().is_empty());
    }
    for unmatched in ["invalid", r#""part,*,two""#] {
        assert_eq!(get(&app, Some(unmatched)).await.status(), StatusCode::OK);
    }
    app.engine
        .lock()
        .unwrap()
        .record_worker_report(
            &id,
            ReportStatus::Waiting,
            "pending",
            Some(QUESTION.into()),
            None,
            None,
            NOW,
        )
        .unwrap();
    let changed = get(&app, Some(tag)).await;
    assert_eq!(changed.status(), StatusCode::OK);
    assert_ne!(changed.headers()["etag"], tag);
    let next = changed.headers()["etag"].to_str().unwrap().to_owned();
    let data: Value =
        serde_json::from_slice(&to_bytes(changed.into_body(), 128 * 1024).await.unwrap()).unwrap();
    assert_eq!(data["briefing"][&id]["kind"], "question");
    app.config.lock().unwrap().default_repo = Some("demo/other".to_owned());
    assert_eq!(get(&app, Some(&next)).await.status(), StatusCode::OK);
}
