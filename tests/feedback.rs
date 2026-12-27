use axum::body::{Body, to_bytes};
use axum::http::Request;
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{AdmissionStrength, ReportStatus, TaskKind, TicketInputKind};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T01:00:00Z";
const PR: &str = "github:pr:demo/export#41";
const ROOT: &str = "/api/feedback";
const ID: &str = "ab010000000000000000000000000001";
const ONE: &str = "/api/feedback/ab010000000000000000000000000001";
const TWO: &str = "/api/feedback/ab010000000000000000000000000002";
const OVERVIEW: &str = "/api/overview?toolchain=false";

fn app() -> SharedAppState {
    SharedAppState {
        engine: Arc::new(Mutex::new(Engine::new("work"))),
        config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(
            "test".into(),
        ))),
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
    }
}

fn ticket(app: &SharedAppState) -> String {
    let mut engine = app.engine.lock().unwrap();
    engine.receive_trigger(
        serde_json::from_value(json!({
            "id":"origin", "source_id":"feishu","source_kind":"feishu","external_id":"1",
            "thread_key":"feishu:topic:chat:1","actor_id":"alice","actor_is_bot":false,
            "addressed_agent":true,"text":"导出重复","at":NOW
        }))
        .unwrap(),
        AdmissionStrength::Explicit,
    );
    let id = engine
        .accept_ticket(
            "origin",
            "导出重复",
            Some("demo/export".into()),
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            NOW,
        )
        .unwrap();
    engine
        .record_worker_report(
            &id,
            ReportStatus::Ready,
            "internal result",
            None,
            Some(PR.into()),
            None,
            NOW,
        )
        .unwrap();
    engine.state.effects.clear();
    id
}

async fn api(app: &SharedAppState, path: &str, payload: Value, status: u16) -> Value {
    let req = if payload.is_null() {
        Request::get(path).body(Body::empty())
    } else {
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
    };
    let res = build_http_router(app.clone())
        .oneshot(req.unwrap())
        .await
        .unwrap();
    let actual = res.status();
    if actual.is_success() {
        assert_eq!(res.headers()["cache-control"], "no-store");
    }
    let data: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(actual.as_u16(), status, "{path} {data}");
    data
}

fn report(id: Option<&str>) -> Value {
    json!({"id":ID,"report":{"origin":"仅内部群","quote":"原话含客户代号","ticket_id":id}})
}

fn verify(brief: Value) -> Value {
    json!({"kind":"verify","version":"v2.8","steps":"超时后重试","evidence":"内部验收记录","brief":brief})
}

async fn change(app: &SharedAppState, revision: u32, action: Value, status: u16) -> Value {
    api(
        app,
        ONE,
        json!({"revision":revision,"action":action}),
        status,
    )
    .await["detail"]
        .take()
}

#[tokio::test]
async fn two_sources_one_merge_independent_replies_and_no_leaks() {
    let app = app();
    let key = ticket(&app);
    let first = api(&app, ROOT, report(Some(&key)), 200).await;
    let mut second = report(Some(&key));
    second["id"] = json!(TWO.rsplit('/').next().unwrap());
    second["report"]["origin"] = json!("另一群");
    api(&app, ROOT, second, 200).await;
    let pending = &first["detail"]["delivery"];
    assert_eq!(pending["can_verify"], false);
    change(&app, 1, verify(pending["revision"].clone()), 400).await;
    app.engine.lock().unwrap().thread_closed(PR, "merged", NOW);
    let before = app.engine.lock().unwrap().state.clone();
    let current = api(&app, ONE, Value::Null, 200).await;
    assert_eq!(
        current["detail"]["delivery"]["prs"],
        json!(["demo/export/pull/41"])
    );
    assert_eq!(current["detail"]["stage"], "reported");
    change(&app, 1, verify(pending["revision"].clone()), 409).await;
    let brief = current["detail"]["delivery"]["revision"].clone();
    let mut missing = verify(brief.clone());
    missing["evidence"] = json!("  ");
    change(&app, 1, missing, 400).await;
    let verified = change(&app, 1, verify(brief), 200).await;
    let draft = verified["item"]["rounds"][0]["draft"].as_str().unwrap();
    assert!(draft.contains("v2.8") && draft.contains("超时后重试"));
    for secret in ["内部", "客户代号", "另一群", "internal", "demo/export"] {
        assert!(!draft.contains(secret));
    }
    change(&app, 2, json!({"kind":"resolve","reply":"提前关闭"}), 400).await;
    change(&app, 2, json!({"kind":"save","body":"核对稿"}), 200).await;
    change(&app, 3, json!({"kind":"contact","body":"已确认文案"}), 200).await;
    let resolved = change(&app, 4, json!({"kind":"resolve","reply":"好了"}), 200).await;
    assert_eq!(resolved["stage"], "resolved");
    assert_eq!(
        api(&app, TWO, Value::Null, 200).await["detail"]["stage"],
        "reported"
    );
    let overview = api(&app, OVERVIEW, Value::Null, 200).await;
    assert_eq!(overview["feedback"], json!({"revision":6,"pending":1}));
    assert!(!overview.to_string().contains("内部"));
    assert_eq!(app.engine.lock().unwrap().state, before);
}

#[tokio::test]
async fn unlinked_recurrence_retains_every_contact_and_survives_reopen() {
    let mut app = app();
    let path = std::env::temp_dir().join(format!("feedback-{}.db", getrandom::u64().unwrap()));
    app.store = Arc::new(SqliteStore::open(&path).unwrap());
    api(&app, ROOT, report(None), 200).await;
    change(&app, 1, verify(Value::Null), 200).await;
    change(&app, 2, json!({"kind":"contact","body":"原文"}), 200).await;
    change(&app, 3, json!({"kind":"resolve","reply":"第一次好了"}), 200).await;
    change(&app, 4, json!({"kind":"reopen","reply":"又出现了"}), 200).await;
    change(
        &app,
        5,
        json!({"kind":"return","brief":"伪造","body":"不要发"}),
        400,
    )
    .await;
    let mut next = verify(Value::Null);
    next["version"] = json!("v3");
    change(&app, 5, next, 200).await;
    drop(app);
    let mut restored = self::app();
    restored.store = Arc::new(SqliteStore::open(&path).unwrap());
    let data = api(&restored, ONE, Value::Null, 200).await;
    let rounds = &data["detail"]["item"]["rounds"];
    assert_eq!(rounds[0]["draft"], "原文");
    assert_eq!(rounds[0]["resolved"]["text"], "第一次好了");
    assert_eq!(rounds[0]["recurrence"]["text"], "又出现了");
    assert_eq!(rounds[1]["version"], "v3");
    assert_eq!(data["detail"]["stage"], "verified");
    drop(restored);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn stale_windows_bad_targets_and_retries_are_safe() {
    let app = app();
    api(&app, ROOT, report(Some("missing")), 400).await;
    let first = api(&app, ROOT, report(None), 200).await;
    assert_eq!(first, api(&app, ROOT, report(None), 200).await);
    let edit = json!({"kind":"edit","report":{"origin":"钉钉","quote":"改正的原话"}});
    let updated = change(&app, 1, edit.clone(), 200).await;
    assert_eq!(updated, change(&app, 1, edit, 200).await);
    api(&app, ROOT, report(None), 409).await;
    change(&app, 1, verify(Value::Null), 409).await;
    change(&app, 2, json!({"kind":"contact","body":"跳过核对"}), 400).await;
    let mut bad = verify(Value::Null);
    bad["steps"] = json!("测".repeat(601));
    change(&app, 2, bad, 400).await;
    let list = api(&app, ROOT, Value::Null, 200).await;
    assert_eq!(list["items"][0]["excerpt"], "改正的原话");
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn recurrence_returns_only_confirmed_text_once_with_ticket_version_guard() {
    let app = app();
    let key = ticket(&app);
    app.engine.lock().unwrap().thread_closed(PR, "merged", NOW);
    let view = api(&app, ROOT, report(Some(&key)), 200).await;
    let brief = view["detail"]["delivery"]["revision"].clone();
    change(&app, 1, verify(brief.clone()), 200).await;
    change(&app, 2, json!({"kind":"contact","body":"试一下"}), 200).await;
    change(&app, 3, json!({"kind":"reopen","reply":"私下回复"}), 200).await;
    let before = app.engine.lock().unwrap().state.clone();
    change(
        &app,
        4,
        json!({"kind":"return","body":"test","brief":"0".repeat(64)}),
        409,
    )
    .await;
    assert_eq!(app.engine.lock().unwrap().state, before);
    let action = json!({"kind":"return","body":"复测仍重复，请排查。","brief":brief});
    let receipt = change(&app, 4, action.clone(), 200).await;
    assert_eq!(receipt["stage"], "returned");
    assert_eq!(receipt, change(&app, 4, action, 200).await);
    let state = app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(state, app.engine.lock().unwrap().state);
    assert_eq!(state.effects.len(), before.effects.len() + 1);
    assert_eq!(state.outbox, before.outbox);
    assert!(matches!(&state.tickets[&key].inputs.last().unwrap().kind,
        TicketInputKind::RouterNote{text} if text=="复测仍重复，请排查。"));
    assert!(!serde_json::to_string(&state).unwrap().contains("私下回复"));
}

#[tokio::test]
async fn rehearsal_replays_each_source_without_reading_or_writing_tickets() {
    let app = app();
    let path = "/api/feedback/rehearsal";
    let before = app.engine.lock().unwrap().state.clone();
    let result = api(
        &app,
        path,
        json!([
            {"id":"retry","actions":[verify(json!("demo")),{"kind":"contact","body":"试试"},
                {"kind":"reopen","reply":"还会"},{"kind":"return","brief":"demo","body":"再查"}]},
            {"id":"double","actions":[{"kind":"resolve","reply":"好了"}]}
        ]),
        200,
    )
    .await;
    assert_eq!(result["examples"][0]["stage"], "returned");
    assert_eq!(result["examples"][1]["stage"], "resolved");
    assert_eq!(api(&app, ROOT, Value::Null, 200).await["items"], json!([]));
    assert_eq!(app.engine.lock().unwrap().state, before);
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[tokio::test]
async fn only_original_human_message_can_anchor_a_report_and_closed_pr_cannot_verify() {
    let app = app();
    let key = ticket(&app);
    let mut source = report(Some(&key));
    source["report"]["origin_id"] = json!("other");
    api(&app, ROOT, source.clone(), 400).await;
    source["report"]["origin_id"] = json!("origin");
    api(&app, ROOT, source.clone(), 400).await;
    source["report"]["quote"] = json!("导出重复");
    app.engine.lock().unwrap().thread_closed(PR, "closed", NOW);
    let created = api(&app, ROOT, source, 200).await;
    let info = &created["detail"]["delivery"];
    assert_eq!(info["can_verify"], false);
    assert_eq!(info["prs"], json!([]));
    change(&app, 1, verify(info["revision"].clone()), 400).await;
}

#[tokio::test]
async fn failed_engine_write_rolls_back_handoff_and_allows_retry() {
    let mut app = app();
    let path =
        std::env::temp_dir().join(format!("feedback-failure-{}.db", getrandom::u64().unwrap()));
    app.store = Arc::new(SqliteStore::open(&path).unwrap());
    let key = ticket(&app);
    app.engine.lock().unwrap().thread_closed(PR, "merged", NOW);
    let before = app.engine.lock().unwrap().state.clone();
    let view = api(&app, ROOT, report(Some(&key)), 200).await;
    let brief = view["detail"]["delivery"]["revision"].clone();
    change(&app, 1, verify(brief.clone()), 200).await;
    change(&app, 2, json!({"kind":"contact","body":"试一下"}), 200).await;
    change(&app, 3, json!({"kind":"reopen","reply":"仍出现"}), 200).await;
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON engine_state BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
    let action = json!({"kind":"return","body":"重新排查","brief":brief});
    change(&app, 4, action.clone(), 500).await;
    assert_eq!(before, app.engine.lock().unwrap().state);
    assert_eq!(
        api(&app, ONE, Value::Null, 200).await["detail"]["stage"],
        "reopened"
    );
    conn.execute_batch("DROP TRIGGER fail").unwrap();
    assert_eq!(change(&app, 4, action, 200).await["stage"], "returned");
    drop(conn);
    drop(app);
    std::fs::remove_file(path).unwrap();
}
