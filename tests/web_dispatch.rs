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
struct Worker;

impl LlmClient for Worker {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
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
            Worker,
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
