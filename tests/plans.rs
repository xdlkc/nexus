use axum::body::{Body, to_bytes};
use axum::http::Request;
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{EffectKind, ReportStatus, TaskKind};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::workers::dispatcher::build_worker_prompt_with_memory;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

const ID: &str = "00000000000000000000000000123456";
const ROOT: &str = "/api/plans";
const REPO: &str = "demo/export";
fn path() -> String {
    format!("{ROOT}/{ID}")
}
fn request() -> Value {
    json!({"id":ID,"source":"私下准备周五演示；甲项；乙项；丙项", "title":"交接计划",
        "items":[{"brief":"甲项","revisit_on":"2026-12-26"},{"brief":"乙项","revisit_on":"2027-01-04"},{"brief":"丙项"}]})
}
fn edit() -> Value {
    json!({"action":"edit","revision":1,"index":0,"entry":{"brief":"甲项改为半分钟","note":"不外发的备忘","revisit_on":"2027-02-01","done":true}})
}
fn dispatch() -> Value {
    json!({"action":"dispatch","revision":1,"repo":REPO,"preset_id":"quick_code","target":TaskKind::QuickCode.default_target(),
        "items":[{"index":1,"brief":"乙项"},{"index":2,"brief":"丙项"}]})
}

struct Fixture {
    app: SharedAppState,
    dir: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("nexus-plans-{}", getrandom::u64().unwrap()));
        let mut cfg = NexusConfig::default_with_state_dir(dir.clone());
        cfg.github.repos = vec![REPO.into()];
        cfg.repositories.insert(REPO.into(), dir.join("checkout"));
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(Engine::new(cfg.worktree_root.to_string_lossy()))),
            store: Arc::new(SqliteStore::open(&dir.join("state.db")).unwrap()),
            config: Arc::new(Mutex::new(cfg)),
        };
        Self { app, dir }
    }
    async fn call(&self, url: &str, body: Option<Value>, expected: u16) -> Value {
        let req = match body {
            Some(data) => Request::post(url)
                .header("content-type", "application/json")
                .body(Body::from(data.to_string())),
            None => Request::get(url).body(Body::empty()),
        }
        .unwrap();
        let res = build_http_router(self.app.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = res.status();
        let data: Value =
            serde_json::from_slice(&to_bytes(res.into_body(), 100000).await.unwrap()).unwrap();
        assert_eq!(status.as_u16(), expected, "{url}: {data}");
        data
    }
    async fn create(&self) -> Value {
        self.call(ROOT, Some(request()), 200).await["plan"].clone()
    }
    async fn change(&self, body: Value, status: u16) -> Value {
        self.call(&path(), Some(body), status).await["plan"].clone()
    }
    async fn read(&self) -> Value {
        self.call(&path(), None, 200).await["plan"].clone()
    }
}

#[tokio::test]
async fn local_edits_survive_restart_without_engine_work_or_overview_text() {
    let mut f = Fixture::new();
    f.app.config.lock().unwrap().github.repos.clear();
    f.call(&path(), None, 404).await;
    let before = f.create().await;
    assert_eq!(f.create().await, before);
    let mut collision = request();
    collision["source"] = json!("different");
    f.call(ROOT, Some(collision), 409).await;
    let updated = f.change(edit(), 200).await;
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["source"], before["source"]);
    assert_eq!(
        updated["items"][0]["history"][0],
        before["items"][0]["current"]
    );
    assert_eq!(updated["items"][1], before["items"][1]);
    f.app.store = Arc::new(SqliteStore::open(&f.dir.join("state.db")).unwrap());
    assert_eq!(f.read().await, updated);
    assert_eq!(f.change(edit(), 200).await, updated);
    let index = f.call(ROOT, None, 200).await;
    let overview = f.call("/api/overview?toolchain=false", None, 200).await;
    assert_eq!(
        overview["plans"],
        json!({"revision":2,"remaining":2,"next_on":"2027-01-04"})
    );
    assert_eq!(index["plans"][0]["title"], "交接计划");
    for private in ["私下准备", "不外发的备忘", "甲项"] {
        assert!(!overview.to_string().contains(private));
        assert!(!index.to_string().contains(private));
    }
    let mut reopen = edit();
    reopen["entry"]["done"] = json!(false);
    f.change(reopen.clone(), 409).await;
    reopen["revision"] = json!(2);
    assert_eq!(
        f.change(reopen, 200).await["items"][0]["history"][0],
        updated["items"][0]["current"]
    );
    assert!(f.app.store.load_engine_state().unwrap().is_none());
    assert!(f.app.engine.lock().unwrap().state.triggers.is_empty());
}

#[tokio::test]
async fn rename_archive_and_restore_preserve_history_and_existing_tickets() {
    let mut f = Fixture::new();
    let first = f.create().await;
    f.change(edit(), 200).await;
    let mut send = dispatch();
    send["revision"] = json!(2);
    send["items"].as_array_mut().unwrap().pop();
    let sent = f.change(send.clone(), 200).await;
    let snapshot = f.app.store.load_engine_state().unwrap().unwrap();

    let rename = json!({"action":"rename","revision":3,"title":"  周五交接  "});
    for invalid in [String::new(), "字".repeat(81)] {
        let mut bad = rename.clone();
        bad["title"] = json!(invalid);
        f.change(bad, 400).await;
    }
    let renamed = f.change(rename.clone(), 200).await;
    assert_eq!(renamed["title"], "周五交接");
    assert_eq!(renamed["created_at"], first["created_at"]);
    assert_eq!(f.change(rename, 200).await, renamed);

    let mut archive = json!({"action":"set_archived","revision":3,"archived":true});
    f.change(archive.clone(), 409).await;
    archive["revision"] = json!(4);
    let archived = f.change(archive.clone(), 200).await;
    assert_eq!(archived["archived"], true);
    assert_eq!(archived["items"], sent["items"]);
    assert_eq!(archived["source"], first["source"]);
    assert_eq!(f.change(archive, 200).await, archived);
    f.app.store = Arc::new(SqliteStore::open(&f.dir.join("state.db")).unwrap());
    assert_eq!(f.read().await, archived);
    let index = f.call(ROOT, None, 200).await;
    assert_eq!(index["plans"][0]["title"], "周五交接");
    assert_eq!(index["plans"][0]["archived"], true);
    assert_eq!(index["plans"][0]["remaining"], 2);
    let overview = f.call("/api/overview?toolchain=false", None, 200).await;
    assert_eq!(
        overview["plans"],
        json!({"revision":5,"remaining":0,"next_on":null})
    );

    send["revision"] = json!(5);
    send["items"] = json!([{"index":2,"brief":"丙项"}]);
    f.change(send, 400).await;
    let restored = f
        .change(
            json!({"action":"set_archived","revision":5,"archived":false}),
            200,
        )
        .await;
    assert_eq!(restored["archived"], false);
    assert_eq!(restored["items"], sent["items"]);
    let overview = f.call("/api/overview?toolchain=false", None, 200).await;
    assert_eq!(
        overview["plans"],
        json!({"revision":6,"remaining":2,"next_on":"2027-01-04"})
    );
    assert_eq!(f.app.store.load_engine_state().unwrap().unwrap(), snapshot);
    assert_eq!(f.app.engine.lock().unwrap().state, snapshot);
}

#[tokio::test]
async fn legacy_and_new_examples_are_distinguished_and_flagged_in_their_own_list() {
    let mut f = Fixture::new();
    let mut example = request();
    example["source"] =
        json!("修好导出重试时的重复下载，准备一分钟的演示讲稿，整理上周的试用反馈。");
    example["title"] = json!("周五产品演示");
    f.call(ROOT, Some(example.clone()), 200).await;

    let db_path = f.dir.join("state.db");
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE work_plans DROP COLUMN archived;
                        UPDATE work_plans SET body=json_remove(body,'$.archived','$.created_at');",
        )
        .unwrap();
    f.app.store = Arc::new(SqliteStore::open(&db_path).unwrap());
    let legacy = f.read().await;
    assert_eq!(legacy["archived"], false);
    assert!(legacy["created_at"].is_null());
    let second_id = "00000000000000000000000000654321";
    example["id"] = json!(second_id);
    f.call(ROOT, Some(example), 200).await;
    let mut same_name = request();
    same_name["id"] = json!("00000000000000000000000000987654");
    same_name["title"] = json!("周五产品演示");
    f.call(ROOT, Some(same_name), 200).await;

    let index = f.call(ROOT, None, 200).await;
    let plans = index["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 3);
    for plan in plans {
        let example = plan["id"] == ID || plan["id"] == second_id;
        assert_eq!(plan["is_example"], example);
        assert_eq!(plan["same_source"], example);
        assert_eq!(plan["created_at"].is_null(), plan["id"] == ID);
    }
    f.change(
        json!({"action":"set_archived","revision":1,"archived":true}),
        200,
    )
    .await;
    let index = f.call(ROOT, None, 200).await;
    assert_eq!(index["plans"][2]["id"], ID);
    assert!(
        index["plans"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["same_source"] == false)
    );
}

#[tokio::test]
async fn rejected_creates_and_edits_do_not_leave_partial_plans() {
    let f = Fixture::new();
    for (key, value) in [
        ("items", json!([{"brief":"only"}])),
        ("id", json!("bad")),
        ("items", json!([{"brief":"  "},{"brief":"test"}])),
        ("items", json!(vec![json!({"brief":"a"}); 9])),
        ("source", json!("x".repeat(4001))),
        ("ticket_id", json!("tkt-1")),
    ] {
        let mut bad = request();
        bad[key] = value;
        f.call(ROOT, Some(bad), 400).await;
    }
    let first = f.create().await;
    for (key, value) in [
        ("revisit_on", json!("2027-02-29")),
        ("note", json!("文".repeat(2001))),
        ("ticket_id", json!("fake")),
    ] {
        let mut bad = edit();
        bad["entry"][key] = value;
        f.change(bad, 400).await;
    }
    assert_eq!(f.read().await, first);
}

#[tokio::test]
async fn only_confirmed_items_run_once_on_distinct_threads_and_one_can_resume() {
    let mut f = Fixture::new();
    f.create().await;
    f.change(edit(), 200).await;
    f.change(dispatch(), 409).await;
    let mut send = dispatch();
    send["revision"] = json!(2);
    let saved = f.change(send.clone(), 200).await;
    assert!(saved["items"][0]["ticket_id"].is_null());
    let a = saved["items"][1]["ticket_id"].as_str().unwrap();
    let b = saved["items"][2]["ticket_id"].as_str().unwrap();
    assert_ne!(a, b);
    let snapshot = f.app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(snapshot.tickets.len(), 2);
    assert_eq!(snapshot.threads.len(), 2);
    assert_eq!(snapshot.effects.len(), 2);
    assert!(
        snapshot
            .effects
            .iter()
            .all(|e| matches!(e.kind, EffectKind::LaunchAssignment { .. }))
    );
    assert!(snapshot.team_dispatches.is_empty() && snapshot.dependencies.is_empty());
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("私下准备")
    );
    assert_ne!(
        snapshot.tickets[a].assignments[0].worktree_dir,
        snapshot.tickets[b].assignments[0].worktree_dir
    );
    fs::write(f.dir.join("MEMORY.md"), "全局记忆").unwrap();
    for (id, own, other) in [(a, "乙项", "丙项"), (b, "丙项", "乙项")] {
        let ticket = &snapshot.tickets[id];
        assert_eq!(ticket.plan_id.as_deref(), Some(ID));
        assert_eq!(snapshot.triggers[&ticket.origin_trigger_id].text, own);
        let prompt = build_worker_prompt_with_memory(
            ticket,
            &ticket.assignments[0],
            Some(&snapshot),
            Some(&f.dir),
        );
        assert!(prompt.contains(own));
        for omitted in [other, "全局记忆", "甲项", "不外发的备忘", "交接计划"] {
            assert!(!prompt.contains(omitted));
        }
    }
    f.app.engine = Arc::new(Mutex::new(Engine::from_state(snapshot.clone())));
    f.app.config.lock().unwrap().github.repos.clear();
    assert_eq!(f.change(send, 200).await, saved);
    assert_eq!(f.app.engine.lock().unwrap().state, snapshot);
    let version = {
        let mut engine = f.app.engine.lock().unwrap();
        engine
            .record_worker_report(a, ReportStatus::Ready, "交付乙", None, None, None, "now")
            .unwrap();
        nexus::runtime::consolidate_memory_file(&f.app.config.lock().unwrap(), &engine.state);
        engine.state.tickets[a].brief_item().unwrap().revision
    };
    assert!(
        !fs::read_to_string(f.dir.join("MEMORY.md"))
            .unwrap()
            .contains("交付乙")
    );
    f.call(
        &format!("/api/tickets/{a}/follow-up"),
        Some(json!({"revision":version,"answer":"只变乙"})),
        200,
    )
    .await;
    let after = f.app.engine.lock().unwrap().state.clone();
    assert_eq!(after.tickets[b], snapshot.tickets[b]);
    assert_eq!(after.tickets[a].assignments.len(), 2);
    assert_eq!(after.triggers, snapshot.triggers);
    let mut rewrite = edit();
    rewrite["revision"] = json!(3);
    rewrite["index"] = json!(1);
    f.change(rewrite, 400).await;
    assert_eq!(f.read().await, saved);
}

#[tokio::test]
async fn dispatch_checks_every_choice_against_the_preview_and_current_settings() {
    let f = Fixture::new();
    let first = f.create().await;
    for (key, value, status) in [
        ("items", json!([]), 400),
        ("repo", json!("else/where"), 400),
        ("target", json!(TaskKind::HardDebug.default_target()), 409),
        ("preset_id", json!("no-such-preset"), 409),
        (
            "items",
            json!([{"index":1,"brief":"乙项"},{"index":1,"brief":"乙项"}]),
            400,
        ),
        (
            "items",
            json!([{"index":1,"brief":"乙项"},{"index":2,"brief":"甲项"}]),
            400,
        ),
        ("items", json!([{"index":7,"brief":"乙项"}]), 400),
    ] {
        let mut bad = dispatch();
        bad[key] = value;
        f.change(bad, status).await;
    }
    assert_eq!(f.read().await, first);
    f.change(edit(), 200).await;
    let mut finished = dispatch();
    finished["revision"] = json!(2);
    finished["items"] = json!([{"index":0,"brief":"甲项改为半分钟"}]);
    f.change(finished, 400).await;
    assert!(f.app.engine.lock().unwrap().state.effects.is_empty());
    assert!(f.app.store.load_engine_state().unwrap().is_none());
}

#[tokio::test]
async fn engine_save_failure_rolls_back_both_the_plan_and_all_tickets() {
    let f = Fixture::new();
    let first = f.create().await;
    let conn = rusqlite::Connection::open(f.dir.join("state.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_work BEFORE INSERT ON engine_state
        BEGIN SELECT RAISE(ABORT,'rejected'); END;",
    )
    .unwrap();
    f.change(dispatch(), 500).await;
    assert_eq!(f.read().await, first);
    assert!(f.app.store.load_engine_state().unwrap().is_none());
    assert!(f.app.engine.lock().unwrap().state.tickets.is_empty());
    conn.execute_batch("DROP TRIGGER reject_work").unwrap();
    f.change(dispatch(), 200).await;
    let mut repeated = dispatch();
    repeated["revision"] = json!(2);
    f.change(repeated, 400).await;
    assert_eq!(f.app.engine.lock().unwrap().state.tickets.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_confirmations_return_the_same_two_tickets() {
    let f = Arc::new(Fixture::new());
    f.create().await;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let post = || {
        let fixture = f.clone();
        let start = barrier.clone();
        tokio::spawn(async move {
            start.wait().await;
            fixture.change(dispatch(), 200).await
        })
    };
    let (first, second) = tokio::join!(post(), post());
    let first = first.unwrap();
    assert_eq!(first, second.unwrap());
    assert_eq!(first["revision"], 2);
    assert_eq!(f.read().await, first);
    let snapshot = f.app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(snapshot.tickets.len(), 2);
    assert_eq!(snapshot.effects.len(), 2);
    assert_eq!(f.app.engine.lock().unwrap().state, snapshot);
}
