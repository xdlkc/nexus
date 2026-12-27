use axum::body::{Body, to_bytes};
use axum::http::Request;
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{AdmissionStrength, ReportStatus, TaskKind};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T01:00:00Z";
const REPO: &str = "demo/export";
const FORMAT: &str = "/api/retest/format";
const DRAFT: &str = "/api/retest/draft";
const LIST: &str = "/api/retest?repo=demo%2Fexport";
const OVERVIEW: &str = "/api/overview?toolchain=false";

struct NoModel;
impl LlmClient for NoModel {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        panic!("preparing a draft must not invoke a model")
    }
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
        let dir = std::env::temp_dir().join(format!("retest-{}", getrandom::u64().unwrap()));
        let mut cfg = NexusConfig::default_with_state_dir(dir.clone());
        cfg.github.repos = vec![REPO.into()];
        cfg.github.gh_bin = dir.join("gh");
        let store = SqliteStore::open(&dir.join("state.db")).unwrap();
        fs::write(
            &cfg.github.gh_bin,
            r#"#!/bin/sh
case "$1:$3" in
  api:*) echo '[]' ;;
  pr:42) echo '{"state":"CLOSED"}' ;;
  pr:*) echo '{"state":"MERGED"}' ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&cfg.github.gh_bin, fs::Permissions::from_mode(0o755)).unwrap();
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(Engine::new("work"))),
            store: Arc::new(store),
            config: Arc::new(Mutex::new(cfg)),
        };
        Self { app, dir }
    }

    fn ticket(&self, repo: &str, number: u64) -> String {
        let mut engine = self.app.engine.lock().unwrap();
        let id = format!("{repo}-{number}");
        let issue = number + 100;
        engine.receive_trigger(
            serde_json::from_value(json!({
                "id":id, "source_id":"gh", "source_kind":"github", "external_id":id,
                "thread_key":format!("github:issue:{repo}#{issue}"), "actor_id":"alice",
                "addressed_agent":true, "actor_is_bot":false, "text":"private input", "at":NOW
            }))
            .unwrap(),
            AdmissionStrength::Explicit,
        );
        let ticket = engine
            .accept_ticket(
                &id,
                "重试",
                Some(repo.into()),
                AdmissionStrength::Explicit,
                vec![],
                TaskKind::QuickCode.default_target(),
                None,
                NOW,
            )
            .unwrap();
        engine
            .record_worker_report(
                &ticket,
                ReportStatus::Ready,
                "复用原文件 {{任务}}",
                None,
                Some(format!("github:pr:{repo}#{number}")),
                Some(format!("https://github.com/{repo}/pull/{number}")),
                NOW,
            )
            .unwrap();
        ticket
    }

    async fn poll(&self) {
        let mut rt = NexusRuntime::new(
            self.app.engine.clone(),
            self.app.store.clone(),
            self.app.config.clone(),
            HeuristicJevClassifier,
            NoModel,
        )
        .unwrap();
        rt.poll_sources(&mut RuntimeTickSummary::default(), NOW)
            .await
            .unwrap();
    }

    async fn request(&self, path: &str, body: Option<Value>, status: u16) -> Value {
        let request = if let Some(body) = body {
            Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
        } else {
            Request::get(path).body(Body::empty())
        }
        .unwrap();
        let response = build_http_router(self.app.clone())
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status, "{path}");
        if path == LIST {
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
    }

    async fn save(&self, version: u32, enabled: bool, pattern: &str, status: u16) -> Value {
        self.request(FORMAT, Some(json!({"repo":REPO,"format":{ "version":version, "enabled":enabled, "pattern":pattern }})), status).await
    }
}

#[tokio::test]
async fn only_new_owned_merges_match_the_enabled_repository() {
    let f = Fixture::new();
    let pattern = "请复测 {{任务}}\n{{汇报}}\n{{PR}} · {{来源}}";
    f.save(0, true, pattern, 200).await;
    let id = f.ticket("Demo/Export", 41);
    f.ticket(REPO, 42);
    f.ticket("other/export", 41);
    let context = f.ticket(REPO, 43);
    let stopped = f.ticket(REPO, 44);
    let mismatch = f.ticket(REPO, 45);
    {
        let mut engine = f.app.engine.lock().unwrap();
        engine.stop_ticket(&stopped, "stop", NOW).unwrap();
        engine.state.tickets.get_mut(&context).unwrap().follows[0].own = false;
        engine.state.tickets.get_mut(&mismatch).unwrap().follows[0].thread_key =
            "github:pr:other/export#45".into();
    }
    assert_eq!(f.request(LIST, None, 200).await["drafts"], json!([]));
    f.poll().await;
    let before = f.app.engine.lock().unwrap().state.clone();
    let book = f.request(LIST, None, 200).await;
    assert_eq!(book["sources"].as_array().unwrap().len(), 1);
    assert_eq!(book["drafts"].as_array().unwrap().len(), 1);
    let d = &book["drafts"][0];
    assert_eq!(d["ticket_id"], id);
    assert_eq!(d["format_version"], 1);
    assert_eq!(
        d["body"],
        "请复测 重试\n复用原文件 {{任务}}\nhttps://github.com/demo/export/pull/41 · https://github.com/demo/export/issues/141"
    );
    assert!(!book.to_string().contains("private input"));
    assert_eq!(
        f.request("/api/retest?repo=other/export", None, 200).await["drafts"],
        json!([])
    );
    let index = f.request(OVERVIEW, None, 200).await;
    assert_eq!(index["retest"]["repos"][REPO]["pending"], 1);
    assert_eq!(index["retest"]["targets"][id]["number"], "41");
    assert!(!index.to_string().contains("请复测"));
    assert_eq!(f.app.engine.lock().unwrap().state, before);
    assert!(before.outbox.is_empty());
    assert_eq!(f.app.store.load_engine_state().unwrap().unwrap(), before);
}

#[tokio::test]
async fn saving_pausing_resuming_and_repolling_do_not_backfill() {
    let f = Fixture::new();
    let pattern = "先核实版本 {{任务}}";
    f.ticket(REPO, 40);
    f.poll().await;
    f.save(0, false, pattern, 200).await;
    f.ticket(REPO, 41);
    f.poll().await;
    f.save(1, true, pattern, 200).await;
    f.ticket(REPO, 43);
    f.poll().await;
    f.save(2, false, pattern, 200).await;
    f.ticket(REPO, 44);
    f.poll().await;
    f.save(3, true, "手机端 {{PR}}", 200).await;
    f.app.config.lock().unwrap().github.followed_pr_threads =
        (40..=44).map(|n| format!("github:pr:{REPO}#{n}")).collect();
    f.ticket(REPO, 45);
    f.poll().await;
    f.poll().await;
    let book = f.request(LIST, None, 200).await;
    assert_eq!(book["sources"].as_array().unwrap().len(), 5);
    assert_eq!(book["drafts"].as_array().unwrap().len(), 2);
    assert_eq!(
        book["drafts"][0]["body"],
        "手机端 https://github.com/demo/export/pull/45"
    );
    assert_eq!(book["drafts"][0]["format_version"], 4);
    assert_eq!(book["drafts"][1]["body"], "先核实版本 重试");
    assert_eq!(book["drafts"][1]["format_version"], 2);
}

#[tokio::test]
async fn separate_versions_retries_and_edits_survive_restart() {
    let mut f = Fixture::new();
    let pattern = "复测 {{PR}}";
    f.save(0, true, pattern, 200).await;
    assert_eq!(f.save(0, true, pattern, 200).await["format"]["version"], 1);
    f.save(0, false, pattern, 409).await;
    f.ticket(REPO, 41);
    f.poll().await;
    let state = f.app.engine.lock().unwrap().state.clone();
    let edit = |revision, body, reviewed| {
        Some(
            json!({"repo":REPO,"edit":{"number":"41","revision":revision,"body":body,"reviewed":reviewed}}),
        )
    };
    f.request(DRAFT, edit(1, "只改这一份", true), 200).await;
    f.app.store = Arc::new(SqliteStore::open(&f.dir.join("state.db")).unwrap());
    let retry = f.request(DRAFT, edit(1, "只改这一份", true), 200).await;
    assert_eq!(retry["edit"]["revision"], 2);
    f.request(DRAFT, edit(1, "过期稿", false), 409).await;
    let overview = f.request(OVERVIEW, None, 200).await;
    assert_eq!(overview["retest"]["repos"][REPO]["pending"], 0);
    assert!(!overview.to_string().contains("只改这一份"));
    let book = f.request(LIST, None, 200).await;
    assert_eq!(book["drafts"][0]["body"], "只改这一份");
    assert_eq!(book["format"]["version"], 1);
    assert_eq!(book["format"]["pattern"], pattern);
    f.request(DRAFT, edit(2, "只改这一份", false), 200).await;
    assert_eq!(
        f.request(OVERVIEW, None, 200).await["retest"]["repos"][REPO]["pending"],
        1
    );
    assert_eq!(f.app.store.load_engine_state().unwrap().unwrap(), state);
}

#[tokio::test]
async fn malformed_or_unbound_requests_and_inferred_links_cannot_generate_drafts() {
    let f = Fixture::new();
    for text in ["", "{{私聊}}", "unfinished {{PR", "{{PR}} }}"] {
        f.save(0, true, text, 400).await;
    }
    for (repo, code) in [("demo/..", 400), ("other/export", 404)] {
        f.request(
            FORMAT,
            Some(json!({"repo":repo,"format":{"version":0,"enabled":true,"pattern":"{{PR}}"}})),
            code,
        )
        .await;
    }
    f.save(0, true, "{{PR}}", 200).await;
    let id = f.ticket(REPO, 41);
    {
        let mut engine = f.app.engine.lock().unwrap();
        let t = engine.state.tickets.get_mut(&id).unwrap();
        t.follows.clear();
        let report = t.assignments[0].latest_report.as_mut().unwrap();
        report.pull_request_url = None;
        report.summary = "看 https://github.com/demo/export/pull/41".into();
    }
    f.poll().await;
    assert_eq!(
        f.request(OVERVIEW, None, 200).await["retest"]["targets"],
        json!({})
    );
    assert_eq!(f.request(LIST, None, 200).await["drafts"], json!([]));
    for (text, code) in [(" ", 400), ("伪造草稿", 409)] {
        f.request(DRAFT,Some(json!({"repo":REPO,"edit":{"revision":1,"number":"41","body":text,"reviewed":false}})),code).await;
    }
}

#[tokio::test]
async fn two_owners_do_not_mix_sources_and_multiple_prs_use_their_own_reports() {
    let f = Fixture::new();
    f.save(0, true, "{{任务}} {{汇报}}", 200).await;
    let one = f.ticket(REPO, 51);
    let two = f.ticket(REPO, 52);
    {
        let mut engine = f.app.engine.lock().unwrap();
        engine.bind_pull_request(&two, "github:pr:Demo/Export#51", true);
        engine.bind_pull_request(&one, "github:pr:demo/export#53", true);
    }
    f.poll().await;
    let book = f.request(LIST, None, 200).await;
    assert_eq!(book["sources"].as_array().unwrap().len(), 2);
    assert_eq!(book["drafts"].as_array().unwrap().len(), 2);
    let first = &book["drafts"][0];
    assert_eq!(first["number"], "53");
    assert!(
        first["body"]
            .as_str()
            .unwrap()
            .contains("未找到对应的交付汇报")
    );
    let second = &book["drafts"][1];
    assert_eq!(second["number"], "52");
    assert!(second["body"].as_str().unwrap().contains("复用原文件"));
    assert_eq!(
        f.request(OVERVIEW, None, 200).await["retest"]["targets"][one]["number"],
        "53"
    );
}
