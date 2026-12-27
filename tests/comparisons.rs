use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const LIST: &str = "/api/comparisons";
const ID: &str = "/api/comparisons/test-pair";
const DEMO: &str = "test-pair";

fn app(store: SqliteStore) -> SharedAppState {
    SharedAppState {
        store: Arc::new(store),
        config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(
            "unused".into(),
        ))),
        engine: Arc::new(Mutex::new(Engine::new("unused"))),
    }
}

async fn call(app: &SharedAppState, path: &str, data: Value, expected: u16) -> String {
    let request = if data.is_null() {
        Request::get(path).body(Body::empty())
    } else {
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(data.to_string()))
    };
    let res = build_http_router(app.clone())
        .oneshot(request.unwrap())
        .await
        .unwrap();
    let status = res.status();
    let text =
        String::from_utf8(to_bytes(res.into_body(), 1_000_000).await.unwrap().to_vec()).unwrap();
    assert_eq!(status, StatusCode::from_u16(expected).unwrap(), "{text}");
    text
}

async fn ok(app: &SharedAppState, path: &str, data: Value) -> Value {
    let value: Value = serde_json::from_str(&call(app, path, data, 200).await).unwrap();
    assert_eq!(value["ok"], true);
    value
}

fn revise() -> Value {
    json!({"revision":1,"change":{"kind":"revise","side":"B","version":1,"viewport":"mobile",
        "part":"action","note":"用 B 版布局，重试放右边，保留 A 版失败原因那句话"}})
}

fn choose(side: &str, revision: usize, version: usize) -> Value {
    json!({"revision":revision,"change":{"kind":"choose","side":side,"version":version,"viewport":"desktop"}})
}

fn discard(revision: usize) -> Value {
    json!({"revision":revision,"change":{"kind":"discard"}})
}

fn no_dispatch(app: &SharedAppState) {
    let state = &app.engine.lock().unwrap().state;
    assert!(state.triggers.is_empty() && state.tickets.is_empty());
    assert!(state.effects.is_empty() && state.outbox.is_empty());
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[tokio::test]
async fn one_draft_and_both_histories_persist_without_dispatch() {
    let dir = std::env::temp_dir().join(format!("compare-{}", getrandom::u64().unwrap()));
    let open = || app(SqliteStore::open(&dir.join("db")).unwrap());
    {
        let service = open();
        let start = json!({"id":DEMO});
        let pair = ok(&service, LIST, start.clone()).await;
        assert_eq!(pair["comparison"]["demo"], true);
        assert_eq!(pair, ok(&service, LIST, start).await);
        let previous = call(&service, &format!("{ID}/B/1"), Value::Null, 200).await;
        let edited = ok(&service, ID, revise()).await;
        assert_eq!(edited, ok(&service, ID, revise()).await);
        let c = &edited["comparison"];
        assert_eq!(c["a"], pair["comparison"]["a"]);
        assert_eq!(c["b"][1]["design"]["reason"], c["a"][0]["design"]["reason"]);
        assert_eq!(c["b"][1]["design"]["right"], true);
        assert_eq!(c["b"][1]["feedback"]["viewport"], "mobile");
        assert_eq!(c["b"][1]["feedback"]["part"], "action");
        assert_eq!(c["b"][1]["feedback"]["other_version"], 1);
        assert_eq!(
            previous,
            call(&service, &format!("{ID}/B/1"), Value::Null, 200).await
        );
        assert_ne!(
            previous,
            call(&service, &format!("{ID}/B/2"), Value::Null, 200).await
        );
        call(&service, ID, choose("B", 1, 1), 409).await;
        call(&service, ID, choose("B", 2, 1), 409).await;
        let result = ok(&service, ID, choose("B", 2, 2)).await;
        assert_eq!(result, ok(&service, ID, choose("B", 2, 2)).await);
        no_dispatch(&service);
    }
    {
        let service = open();
        let result = ok(&service, ID, Value::Null).await;
        let c = &result["comparison"];
        let draft = c["outcome"]["draft"].as_str().unwrap();
        assert!(
            draft.contains("B 版第 2 稿")
                && draft.contains("右侧")
                && draft.contains("网络连接超时")
        );
        assert!(!draft.contains("页顶提醒") && !draft.contains("保留 A 版"));
        assert_eq!(c["revision"], 3);
        assert_eq!(
            ok(&service, LIST, Value::Null).await["items"][0]["status"],
            "chosen"
        );
        call(&service, ID, choose("A", 3, 1), 409).await;
        call(&service, ID, discard(3), 409).await;
        for path in ["A/1", "B/1", "B/2"] {
            call(&service, &format!("{ID}/{path}"), Value::Null, 200).await;
        }
        no_dispatch(&service);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn custom_pair_is_data_only_and_discard_is_final() {
    let service = app(SqliteStore::open_in_memory().unwrap());
    let request = json!({"id":DEMO,"brief":{"prompt":"上传失败提示","item":"</script><strong>样例","reason_b":"仅在行内显示","action":"重新上传"}});
    let pair = ok(&service, LIST, request).await;
    assert_eq!(pair["comparison"]["demo"], false);
    assert_eq!(pair["comparison"]["sample"]["page"], "上传记录");
    for side in ["A", "B"] {
        let html = call(&service, &format!("{ID}/{side}/1"), Value::Null, 200).await;
        assert!(html.contains("重新上传") && html.contains("样例"));
        assert!(!html.contains("</script><strong>样例"));
        assert_eq!(html.contains("仅在行内显示"), side == "B");
    }
    call(&service, LIST, json!({"id":DEMO}), 409).await;
    let result = ok(&service, ID, discard(1)).await;
    assert_eq!(
        result["comparison"]["outcome"],
        json!({"status":"discarded"})
    );
    assert_eq!(result, ok(&service, ID, discard(1)).await);
    call(&service, ID, choose("A", 2, 1), 409).await;
    let mut change = revise();
    change["revision"] = json!(2);
    call(&service, ID, change, 409).await;
    no_dispatch(&service);
}

#[tokio::test]
async fn malformed_requests_and_noops_leave_the_revision_usable() {
    let service = app(SqliteStore::open_in_memory().unwrap());
    call(&service, ID, Value::Null, 404).await;
    call(
        &service,
        LIST,
        json!({"id":DEMO,"brief":{"prompt":" "}}),
        400,
    )
    .await;
    ok(&service, LIST, json!({"id":DEMO})).await;
    for (field, value, response) in [
        ("part", json!("unknown"), 422),
        ("viewport", json!("wide"), 422),
        ("side", json!("C"), 422),
        ("version", json!(0), 409),
        ("note", json!(""), 400),
        ("note", json!("重试按钮很合适"), 400),
        ("patch", json!({"action": "  "}), 400),
        ("patch", json!({"script":"invalid"}), 422),
    ] {
        let mut request = revise();
        request["change"][field] = value;
        call(&service, ID, request, response).await;
    }
    call(&service, &format!("{ID}/B/0"), Value::Null, 404).await;
    call(&service, &format!("{ID}/A/2"), Value::Null, 404).await;
    let result = ok(&service, ID, choose("A", 1, 1)).await;
    assert_eq!(result["comparison"]["outcome"]["side"], "A");
    no_dispatch(&service);
}

#[tokio::test]
async fn cross_version_change_cannot_silently_read_new_copy() {
    let service = app(SqliteStore::open_in_memory().unwrap());
    ok(&service, LIST, json!({"id":DEMO})).await;
    let edit_a = json!({"revision":1, "change":{"kind":"revise", "side":"A", "version":1, "viewport":"desktop",
        "note":"", "patch":{"reason":"新的提示"}}});
    ok(&service, ID, edit_a).await;
    call(&service, ID, revise(), 409).await;
    let mut fresh = revise();
    fresh["revision"] = json!(2);
    let result = ok(&service, ID, fresh).await;
    assert_eq!(result["comparison"]["b"][1]["design"]["reason"], "新的提示");
    assert_eq!(result["comparison"]["b"][1]["feedback"]["other_version"], 2);
    no_dispatch(&service);
}
