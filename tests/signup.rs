//! Exercise the real, disjoint routers and on-disk SQLite transactions.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::http::{SharedAppState, build_http_router, build_signup_router};
use nexus::infra::store::SqliteStore;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("nexus-signup-{}", getrandom::u64().unwrap())))
    }

    fn connect(&self) -> (Router, Router) {
        let store = Arc::new(SqliteStore::open(&self.0.join("test.db")).unwrap());
        let admin = build_http_router(SharedAppState {
            engine: Arc::new(Mutex::new(Engine::new("test"))),
            config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(
                self.0.clone(),
            ))),
            store: store.clone(),
        });
        (admin, build_signup_router(store))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn request(
    router: &Router,
    path: &str,
    auth: Option<(&str, &str)>,
    body: Value,
) -> (u16, Value) {
    let mut req = Request::builder().uri(path);
    if let Some((token, key)) = auth {
        req = req
            .header("authorization", format!("Bearer {token}"))
            .header("x-signup-key", key.repeat(64));
    }
    let req = if body.is_null() {
        req.body(Body::empty())
    } else {
        req.method("POST")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
    };
    let result = router.clone().oneshot(req.unwrap()).await.unwrap();
    let status = result.status().as_u16();
    let bytes = to_bytes(result.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn admin(router: &Router, path: &str, body: Value) -> Value {
    let (status, data) = request(router, path, None, body).await;
    assert_eq!(status, 200, "{data}");
    data
}

async fn publish(router: &Router, prompt: &str) -> Value {
    let sheet = admin(router, "/api/signups", json!({"prompt":prompt})).await;
    assert!(sheet["share"].is_null());
    admin(
        router,
        "/api/signups/1",
        json!({"revision":sheet["preview"]["revision"],"change":{"action":"publish"}}),
    )
    .await
}

fn join(revision: u64, name: &str, device: &str, slot: &Value, wait: bool) -> Value {
    json!({"revision":revision,"change":{"action":"join","name":name,"choice":{"device":device, "slot":slot},"wait":wait}})
}

#[tokio::test]
async fn public_surface_is_scoped_to_one_sheet_and_one_browser() {
    let db = Fixture::new();
    let (owner, public) = db.connect();
    let sheet = publish(&owner, "下周找六个人测导出，安卓、iOS各三个，内部说明").await;
    let token = sheet["share"].as_str().unwrap();
    let a = Some((token, "a"));
    let b = Some((token, "b"));
    for path in [
        "/",
        "/api/config",
        "/api/tickets",
        "/api/overview",
        "/api/signups",
        "/api/signups/1",
        "/api/state",
    ] {
        assert_eq!(
            request(&public, path, a, Value::Null).await.0,
            404,
            "{path}"
        );
    }
    assert_eq!(
        request(&public, "/api/join", None, Value::Null).await.0,
        404
    );
    assert_eq!(
        request(&public, "/api/join", Some((token, "x")), Value::Null)
            .await
            .0,
        403
    );
    let slot = &sheet["preview"]["slots"][0]["start"];
    let msg = join(2, "小飞", "安卓", slot, false);
    let (status, receipt) = request(&public, "/api/join", a, msg.clone()).await;
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(receipt["mine"]["name"], "小飞");
    assert_eq!(request(&public, "/api/join", a, msg).await.0, 409);
    assert_eq!(
        request(&public, "/api/join", a, join(3, "飞", "iOS", slot, false))
            .await
            .0,
        409
    );
    let other = request(&public, "/api/join", b, Value::Null).await.1;
    assert_eq!(other["groups"][0]["remaining"], 2);
    assert!(other["mine"].is_null());
    for hidden in [
        "小飞",
        "内部说明",
        "share",
        "rules",
        "invitations",
        "people",
        "owner",
        "prompt",
    ] {
        assert!(!other.to_string().contains(hidden), "{hidden}");
    }
    let cancel = json!({"revision":3,"change":{"action":"cancel","id":receipt["mine"]["id"]}});
    assert_eq!(
        request(&public, "/api/join", b, cancel.clone()).await.0,
        403
    );
    drop((owner, public));
    let (owner, public) = db.connect();
    assert_eq!(
        request(&public, "/api/join", a, Value::Null).await.1,
        receipt
    );
    assert_eq!(request(&public, "/api/join", a, cancel).await.0, 200);
    let after = admin(&owner, "/api/signups/1", Value::Null).await;
    assert_eq!(after["people"], json!([]));
    assert_eq!(after["invitations"].as_array().unwrap().len(), 1);
    assert_eq!(
        admin(&owner, "/api/signups", Value::Null).await["sheets"][0]["title"],
        "导出复测"
    );
    assert!(
        !admin(&owner, "/api/overview?toolchain=false", Value::Null)
            .await
            .to_string()
            .contains(token)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_connections_contend_for_last_seat_and_waitlist_promotion() {
    let db = Fixture::new();
    let (owner, left) = db.connect();
    let (_, right) = db.connect();
    let sheet = publish(&owner, "下周找1人测导出，每时段限1人").await;
    let token = sheet["share"].as_str().unwrap();
    let slot = &sheet["preview"]["slots"][0]["start"];
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let compete = |router: Router, key: &'static str| {
        let token = token.to_string();
        let msg = join(2, key, "不限设备", slot, false);
        let barrier = barrier.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            let (status, value) = request(&router, "/api/join", Some((&token, key)), msg).await;
            (key, status, value)
        })
    };
    let (a, b) = tokio::join!(compete(left.clone(), "a"), compete(right, "b"));
    let mut attempts = [a.unwrap(), b.unwrap()];
    attempts.sort_by_key(|a| a.1);
    let [(won, 200, receipt), (lost, 409, _)] = attempts else {
        panic!("unexpected response: {attempts:?}")
    };
    assert_eq!(
        request(
            &left,
            "/api/join",
            Some((token, lost)),
            join(3, lost, "不限设备", slot, false)
        )
        .await
        .0,
        409
    );
    let (status, waiting) = request(
        &left,
        "/api/join",
        Some((token, lost)),
        join(3, lost, "不限设备", slot, true),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(waiting["mine"]["status"], "waiting");
    let cancel = json!({"revision":4,"change":{"action":"cancel","id":receipt["mine"]["id"]}});
    assert_eq!(
        request(&left, "/api/join", Some((token, won)), cancel)
            .await
            .0,
        200
    );
    let offer = admin(&owner, "/api/signups/1", Value::Null).await;
    assert_eq!(offer["invitations"][0]["id"], waiting["mine"]["id"]);
    assert_eq!(offer["preview"]["slots"][0]["remaining"], 0);
    let promote = json!({"revision":5,"change":{"action":"promote","id":waiting["mine"]["id"]}});
    let filled = admin(&owner, "/api/signups/1", promote.clone()).await;
    assert_eq!(filled["people"].as_array().unwrap().len(), 1);
    assert_eq!(filled["invitations"], json!([]));
    assert_eq!(
        request(&owner, "/api/signups/1", None, promote).await.0,
        409
    );
    let mine = request(&left, "/api/join", Some((token, lost)), Value::Null)
        .await
        .1;
    assert_eq!(mine["mine"]["status"], "confirmed");
}

#[tokio::test]
async fn invalid_or_stale_changes_do_not_replace_confirmed_or_waiting_people() {
    let db = Fixture::new();
    let (owner, public) = db.connect();
    let sheet = publish(&owner, "安卓、iOS 各3人，每时段限2人").await;
    let token = sheet["share"].as_str().unwrap();
    let lunch = &sheet["preview"]["slots"][1]["start"];
    for (i, key) in ["a", "b", "c"].into_iter().enumerate() {
        let body = join(2 + i as u64, key, "安卓", lunch, i == 2);
        assert_eq!(
            request(&public, "/api/join", Some((token, key)), body)
                .await
                .0,
            200
        );
    }
    let before = admin(&owner, "/api/signups/1", Value::Null).await;
    for (revision, text) in [
        (5, "午休别安排"),
        (5, "安卓改成1个"),
        (5, "每时段限1人"),
        (3, "安卓改为4人"),
    ] {
        let body = json!({"revision":revision,"change":{"action":"edit","text":text}});
        assert_eq!(
            request(&owner, "/api/signups/1", None, body).await.0,
            409,
            "{text}"
        );
        assert_eq!(admin(&owner, "/api/signups/1", Value::Null).await, before);
    }
    let mut rules = before["rules"].clone();
    rules["per_slot"] = json!(3);
    let after = admin(
        &owner,
        "/api/signups/1",
        json!({"revision":5,"change":{"action":"set","rules":rules}}),
    )
    .await;
    assert_eq!(after["people"][2]["status"], "reserved");
    assert_eq!(after["invitations"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn same_snapshot_can_fill_multiple_places_but_not_replay_a_canceled_registration() {
    let db = Fixture::new();
    let (owner, public) = db.connect();
    let sheet = publish(&owner, "下周找三个人测支付，每场限两人").await;
    let token = sheet["share"].as_str().unwrap();
    let slot = &sheet["preview"]["slots"][0]["start"];
    for (key, status) in [("a", 200), ("b", 200), ("c", 409)] {
        let msg = join(2, key, "不限设备", slot, false);
        let reply = request(&public, "/api/join", Some((token, key)), msg).await;
        assert_eq!(reply.0, status, "{reply:?}");
    }
    let cancel = json!({"revision":4,"change":{"action":"cancel","id":3}});
    assert_eq!(
        request(&public, "/api/join", Some((token, "a")), cancel)
            .await
            .0,
        200
    );
    let replay = join(2, "a", "不限设备", slot, false);
    assert_eq!(
        request(&public, "/api/join", Some((token, "a")), replay)
            .await
            .0,
        409
    );
    let updated = admin(
        &owner,
        "/api/signups/1",
        json!({"revision":5,"change":{"action":"edit","text":"去掉午休"}}),
    )
    .await;
    assert_eq!(updated["people"].as_array().unwrap().len(), 1);
    let previous_rules = join(5, "c", "不限设备", slot, false);
    assert_eq!(
        request(&public, "/api/join", Some((token, "c")), previous_rules)
            .await
            .0,
        409
    );
    let fresh = join(6, "c", "不限设备", slot, false);
    assert_eq!(
        request(&public, "/api/join", Some((token, "c")), fresh)
            .await
            .0,
        200
    );
    assert_eq!(
        admin(&owner, "/api/signups/1", Value::Null).await["invitations"],
        json!([])
    );
}
