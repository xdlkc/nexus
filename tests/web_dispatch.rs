use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{AcceptMode, ReportStatus};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T10:00:00Z";
#[derive(Default)]
struct Worker {
    missing_key: bool,
    transient_failures: usize,
    calls: std::sync::atomic::AtomicUsize,
}

impl LlmClient for Worker {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        let attempt = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.missing_key {
            return Err(nexus::router::llm::MissingApiKey("ANTHROPIC_API_KEY").into());
        }
        if attempt < self.transient_failures {
            anyhow::bail!("private provider error");
        }
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "report".into(),
                name: "worker_report".into(),
                arguments: json!({"status":"ready","summary":"done"}),
            }],
        })
    }
}

struct Fixture {
    root: PathBuf,
    app: SharedAppState,
    runtime: NexusRuntime<HeuristicJevClassifier, Worker>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new(repos: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nexus-dispatch-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let mut cfg = NexusConfig::default_with_state_dir(root.clone());
        cfg.default_repo = repos.first().map(|s| s.to_string());
        for repo in repos {
            let dir = root.join(repo);
            fs::create_dir_all(&dir).unwrap();
            let git = |args: &[&str]| {
                let out = Command::new("git")
                    .current_dir(&dir)
                    .args([
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.test",
                        "-c",
                        "core.hooksPath=/dev/null",
                    ])
                    .args(args)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
            };
            git(&["init", "-q", "-b", "main"]);
            fs::write(dir.join("marker"), repo).unwrap();
            git(&["add", "marker"]);
            git(&["commit", "-qm", "fixture"]);
            git(&["remote", "add", "origin", "."]);
            cfg.github.repos.push(repo.to_string());
            cfg.repositories.insert(repo.to_string(), dir);
        }
        let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
        engine.state.accept_mode = Some(AcceptMode::Auto);
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(engine)),
            config: Arc::new(Mutex::new(cfg)),
            store: Arc::new(SqliteStore::open_in_memory().unwrap()),
        };
        let runtime = NexusRuntime::new(
            app.engine.clone(),
            app.store.clone(),
            app.config.clone(),
            HeuristicJevClassifier,
            Worker::default(),
        )
        .unwrap();
        Self { root, app, runtime }
    }

    async fn submit(&self, repo: Option<&str>, text: &str, harness: &str) -> (StatusCode, Value) {
        let thread = repo
            .map(|r| format!("web:repo:{r}:web_1"))
            .unwrap_or_else(|| "web:general:web_1".into());
        let payload = json!({
            "id":"web-trig-1","source_id":"web-workspace","source_kind":"slack",
            "external_id":"web_1","thread_key":thread,"actor_id":"tester","actor_is_bot":false,
            "addressed_agent":true,"text":text,"inline_target":{"harness":harness},"at":NOW,
            "meta":{"origin":"web-workspace","repo":repo},
            "reply_channel":{"kind":"generic_im","source_id":"web-workspace","source_kind":"slack","conversation_id":repo.unwrap_or("general"),"thread_id":thread}
        });
        let response = build_http_router(self.app.clone())
            .oneshot(
                Request::post("/api/triggers")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        (
            response.status(),
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap(),
        )
    }

    async fn drain(&mut self, now: &str) {
        self.runtime
            .drain_effects(&mut RuntimeTickSummary::default(), now)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn explicit_web_repo_wins_over_text_and_duplicate_basenames() {
    for (chosen, other, text) in [
        ("lab/alpha", "lab/beta", "请列出与 beta 对接的文档"),
        ("alpha/shop", "beta/shop", "请列出工作目录说明文档"),
    ] {
        let mut f = Fixture::new(&[chosen, other]);
        assert_eq!(
            f.submit(Some(chosen), text, "pi-native").await.0,
            StatusCode::OK
        );
        f.drain(NOW).await;
        let state = f.app.store.load_engine_state().unwrap().unwrap();
        assert_eq!(state.triggers["web-trig-1"].meta["repo"], chosen);
        let ticket = state.tickets.values().next().unwrap();
        assert_eq!(ticket.repo.as_deref(), Some(chosen));
        let assignment = ticket.latest_assignment().unwrap();
        assert_eq!(
            assignment.latest_report.as_ref().unwrap().status,
            ReportStatus::Ready
        );
        assert_eq!(
            fs::read_to_string(Path::new(&assignment.worktree_dir).join("marker")).unwrap(),
            chosen
        );
    }
}

#[tokio::test]
async fn missing_or_removed_web_mapping_never_falls_back_to_another_checkout() {
    let mut f = Fixture::new(&["lab/beta", "lab/alpha"]);
    let (code, body) = f.submit(Some("other/beta"), "inspect", "pi-native").await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("重新选择"));
    assert!(f.app.engine.lock().unwrap().state.triggers.is_empty());
    assert_eq!(
        f.submit(Some("lab/alpha"), "inspect", "pi-native").await.0,
        StatusCode::OK
    );
    f.app
        .config
        .lock()
        .unwrap()
        .repositories
        .remove("lab/alpha");
    f.drain(NOW).await;
    let state = f.app.store.load_engine_state().unwrap().unwrap();
    let assignment = state
        .tickets
        .values()
        .next()
        .unwrap()
        .latest_assignment()
        .unwrap();
    assert_eq!(
        assignment.latest_report.as_ref().unwrap().status,
        ReportStatus::Blocked
    );
    assert!(!Path::new(&assignment.worktree_dir).exists());
}

impl Fixture {
    async fn start_without_cli(&mut self, harness: &str) {
        // A non-executable file takes precedence over any real host installation.
        fs::write(self.root.join("worker-bin/codex"), "").unwrap();
        assert_eq!(
            self.submit(None, "请列出文档", harness).await.0,
            StatusCode::OK
        );
        self.drain(NOW).await;
    }

    fn assert_terminal(&self, expected: ReportStatus, detail: &str) {
        let state = self.app.store.load_engine_state().unwrap().unwrap();
        assert!(state.effects.is_empty());
        assert_eq!(self.runtime.slots.active_count(), 0);
        let restored = Engine::from_state(state);
        let ticket = restored.state.tickets.values().next().unwrap();
        let assignment = ticket.latest_assignment().unwrap();
        assert_eq!(
            assignment.status,
            nexus::core::model::AssignmentStatus::Ended
        );
        let report = assignment.latest_report.as_ref().unwrap();
        assert_eq!(report.status, expected);
        assert!(report.summary.contains(detail), "{}", report.summary);
        assert!(report.summary.contains("重试"));
        assert!(!report.summary.contains("private provider error"));
        let item = ticket.brief_item().unwrap();
        assert_eq!(item.kind, nexus::core::briefing::BriefKind::Blocked);
        assert!(item.can_follow_up);
    }
}

#[tokio::test]
async fn missing_model_key_and_unavailable_fallback_block_once() {
    let mut f = Fixture::new(&[]);
    f.runtime.llm.missing_key = true;
    f.start_without_cli("pi-native").await;
    f.assert_terminal(ReportStatus::Blocked, "ANTHROPIC_API_KEY");
    assert_eq!(*f.runtime.llm.calls.get_mut(), 1);
}

#[tokio::test]
async fn unavailable_cli_blocks_with_a_retry_path() {
    let mut f = Fixture::new(&[]);
    f.start_without_cli("codex").await;
    f.assert_terminal(ReportStatus::Blocked, "codex");
}

#[tokio::test]
async fn transient_launch_retries_only_when_due_and_can_recover() {
    let mut f = Fixture::new(&[]);
    f.runtime.llm.transient_failures = 1;
    f.start_without_cli("pi-native").await;
    f.drain("2026-12-27T10:00:01Z").await;
    let saved = f.app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(saved.effects[0].attempts, 1);
    assert_eq!(*f.runtime.llm.calls.get_mut(), 1);
    f.drain("2026-12-27T10:00:02Z").await;
    assert_eq!(*f.runtime.llm.calls.get_mut(), 2);
    let saved = f.app.store.load_engine_state().unwrap().unwrap();
    assert!(saved.effects.is_empty());
    assert_eq!(
        saved
            .tickets
            .values()
            .next()
            .unwrap()
            .latest_assignment()
            .unwrap()
            .latest_report
            .as_ref()
            .unwrap()
            .status,
        ReportStatus::Ready
    );
}

#[tokio::test]
async fn exhausted_retries_end_the_assignment_and_persist_the_brief() {
    let mut f = Fixture::new(&[]);
    f.runtime.llm.transient_failures = usize::MAX;
    f.start_without_cli("pi-native").await;
    for seconds in [2, 6, 14, 30] {
        f.drain(&format!("2026-12-27T10:00:{seconds:02}Z")).await;
    }
    f.assert_terminal(ReportStatus::Failed, "5 次");
    assert_eq!(*f.runtime.llm.calls.get_mut(), 5);
}

#[tokio::test]
async fn restart_repairs_legacy_web_launch_only_if_no_retry_is_scheduled() {
    let mut f = Fixture::new(&[]);
    f.runtime.llm.transient_failures = 1;
    f.start_without_cli("pi-native").await;
    let restart = || {
        let state = f.app.store.load_engine_state().unwrap().unwrap();
        NexusRuntime::new(
            Arc::new(Mutex::new(Engine::from_state(state))),
            f.app.store.clone(),
            f.app.config.clone(),
            HeuristicJevClassifier,
            Worker::default(),
        )
        .unwrap()
    };
    let runtime = restart();
    let mut snapshot = runtime.engine.lock().unwrap().state.clone();
    let ticket = snapshot.tickets.values().next().unwrap();
    assert!(ticket.brief_item().is_none());
    assert!(snapshot.effects[0].retry_after_ms.is_some());
    snapshot.effects.clear();
    f.app.store.save_engine_state(&snapshot, NOW).unwrap();
    let mut repaired = restart();
    repaired
        .drain_effects(&mut RuntimeTickSummary::default(), NOW)
        .await
        .unwrap();
    f.assert_terminal(ReportStatus::Blocked, "没有找到");
    let saved = f.app.store.load_engine_state().unwrap().unwrap();
    assert_eq!(restart().engine.lock().unwrap().state, saved);
}
