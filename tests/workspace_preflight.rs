use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ExecutionTarget, HarnessKind, ReportStatus, SourceKindId,
    ThinkEffort, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use nexus::workers::driver::{WorkerTraceStep, read_worker_trace_steps};
use nexus::workers::preflight::WorkspaceProfile;
use nexus::workers::worktree::prepare_worktree;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

const REPO: &str = "acme/widget";
const NOW: &str = "2026-12-01T00:00:00Z";

#[derive(Default)]
struct Worker(Mutex<Vec<String>>);

impl LlmClient for Worker {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        self.0
            .lock()
            .unwrap()
            .push(request.messages[1].content.clone());
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "report".into(),
                name: "worker_report".into(),
                arguments: json!({"status":"waiting","question":"Which file should I inspect?"}),
            }],
        })
    }
}

fn git(checkout: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(checkout)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.test"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

struct Fixture {
    dir: PathBuf,
    ticket: String,
    runtime: NexusRuntime<HeuristicJevClassifier, Worker>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn new(profile: WorkspaceProfile) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nexus-preflight-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        let repo = dir.join("repo");
        fs::create_dir(&dir).unwrap();
        fs::create_dir_all(repo.join("web")).unwrap();
        fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(repo.join("Cargo.lock"), "version = 4\n").unwrap();
        fs::write(repo.join("web/package.json"), "{}").unwrap();
        fs::write(
            repo.join("web/package-lock.json"),
            r#"{"lockfileVersion":3}"#,
        )
        .unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "."]);
        let tree = git(&repo, &["write-tree"]);
        let head = git(&repo, &["commit-tree", &tree, "-m", "fixture"]);
        git(&repo, &["update-ref", "refs/heads/main", &head]);
        git(&repo, &["remote", "add", "origin", "."]);

        let mut cfg = NexusConfig::default_with_state_dir(dir.clone());
        cfg.repositories.insert(REPO.into(), repo);
        cfg.workspace_profiles.insert(REPO.into(), profile);
        cfg.max_concurrent_workers = 1;
        let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
        engine.receive_trigger(
            Trigger {
                id: "issue".into(),
                source_kind: SourceKindId::Github,
                source_id: cfg.github.source_id.clone(),
                external_id: "42".into(),
                thread_key: format!("github:issue:{REPO}#42"),
                actor_id: "tester".into(),
                actor_is_bot: false,
                addressed_agent: true,
                text: "Inspect the workspace".into(),
                reply_to_trigger_id: None,
                inline_target: None,
                reply_channel: None,
                at: NOW.into(),
                meta: Default::default(),
            },
            AdmissionStrength::Explicit,
        );
        let ticket = engine
            .accept_ticket(
                "issue",
                "Inspect the workspace",
                None,
                AdmissionStrength::Explicit,
                vec![],
                ExecutionTarget {
                    harness: HarnessKind::PiNative,
                    provider: "mock".into(),
                    model: "mock".into(),
                    think_effort: ThinkEffort::Low,
                },
                None,
                NOW,
            )
            .unwrap();
        let runtime = NexusRuntime::new(
            Arc::new(Mutex::new(engine)),
            Arc::new(SqliteStore::open_in_memory().unwrap()),
            Arc::new(Mutex::new(cfg)),
            HeuristicJevClassifier,
            Worker::default(),
        )
        .unwrap();
        let fixture = Self {
            dir,
            ticket,
            runtime,
        };
        fixture.mock("cargo", "test -f Cargo.lock");
        fixture.mock("node", r#"test "$*" = "--version""#);
        fixture.mock(
            "npm",
            r#"if [ "$1" = ci ]; then test -f package-lock.json; mkdir node_modules; fi"#,
        );
        fixture
    }

    // Per-runtime executables keep parallel tests isolated without changing PATH globally.
    fn mock(&self, tool: &str, script: &str) {
        let path = self.dir.join("worker-bin").join(tool);
        fs::write(
            &path,
            format!(
                r#"#!/bin/sh
set -eu
echo "$*" >> "$0.log"
test -z "${{GH_TOKEN:-}}${{GITHUB_TOKEN:-}}${{OPENAI_API_KEY:-}}${{NPM_TOKEN:-}}"
{script}
"#
            ),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn calls(&self, tool: &str) -> String {
        fs::read_to_string(self.dir.join(format!("worker-bin/{tool}.log"))).unwrap_or_default()
    }

    async fn prepare(&self) -> PathBuf {
        let ticket = self.runtime.engine.lock().unwrap().state.tickets[&self.ticket].clone();
        let path = PathBuf::from(&ticket.assignments[0].worktree_dir);
        prepare_worktree(Some(&self.dir.join("repo")), &path, &ticket.short_name)
            .await
            .unwrap();
        path
    }

    fn follow_up(&self) {
        let mut engine = self.runtime.engine.lock().unwrap();
        let mut reply = engine.state.triggers["issue"].clone();
        reply.id = format!("reply-{}", engine.state.triggers.len());
        reply.external_id = reply.id.clone();
        reply.text = "Check again".into();
        engine.receive_trigger(reply, AdmissionStrength::Explicit);
    }

    async fn drain(&mut self) -> usize {
        let mut summary = RuntimeTickSummary::default();
        self.runtime.drain_effects(&mut summary, NOW).await.unwrap();
        assert_eq!(self.runtime.slots.active_count(), 0);
        summary.launched_assignments
    }

    fn trace(&self) -> Vec<WorkerTraceStep> {
        let engine = self.runtime.engine.lock().unwrap();
        let assignment = engine.state.tickets[&self.ticket]
            .latest_assignment()
            .unwrap();
        read_worker_trace_steps(&self.dir, &assignment.id)
    }

    fn assert_blocked(&self, reason: &str) {
        assert!(self.runtime.llm.0.lock().unwrap().is_empty());
        let state = self.runtime.store.load_engine_state().unwrap().unwrap();
        assert!(state.effects.is_empty());
        let ticket = &state.tickets[&self.ticket];
        assert!(ticket.is_open());
        assert!(ticket.inputs.iter().all(|input| !input.read_by_worker));
        assert_eq!(ticket.assignments.len(), 1);
        let assignment = &ticket.assignments[0];
        assert_eq!(assignment.status, AssignmentStatus::Ended);
        let report = assignment.latest_report.as_ref().unwrap();
        assert_eq!(report.status, ReportStatus::Blocked);
        assert!(report.summary.contains(reason), "{}", report.summary);
        let trace = self.trace();
        assert!(trace.iter().all(|step| step.kind == "preflight"));
        let result: Value = serde_json::from_str(&trace.last().unwrap().detail).unwrap();
        assert_eq!(result["passed"], false);
        assert!(result.to_string().contains(reason));
    }
}

#[tokio::test]
async fn legacy_config_disables_preflight() {
    let mut f = Fixture::new(WorkspaceProfile::RustLocked {});
    let mut legacy = json!(&*f.runtime.config.lock().unwrap());
    legacy.as_object_mut().unwrap().remove("workspace_profiles");
    fs::write(f.dir.join("config.json"), legacy.to_string()).unwrap();
    let cfg = NexusConfig::load_or_default(&f.dir).unwrap();
    assert_eq!(cfg.workspace_profile(REPO), WorkspaceProfile::Disabled {});
    *f.runtime.config.lock().unwrap() = cfg;
    fs::remove_file(f.prepare().await.join("Cargo.lock")).unwrap();
    assert_eq!(f.drain().await, 1);
    assert!(f.calls("cargo").is_empty());
    assert!(f.trace().iter().all(|step| step.kind != "preflight"));
    assert!(!f.runtime.llm.0.lock().unwrap()[0].contains("Workspace verification"));
}

#[tokio::test]
async fn missing_manifest_blocks_before_llm() {
    let mut f = Fixture::new(WorkspaceProfile::RustLocked {});
    fs::remove_file(f.prepare().await.join("Cargo.lock")).unwrap();
    f.follow_up();
    assert_eq!(f.drain().await, 0);
    assert_eq!(f.drain().await, 0);
    f.assert_blocked("Cargo.lock");
    assert!(f.calls("cargo").is_empty());
    assert_eq!(
        f.runtime.engine.lock().unwrap().state.tickets[&f.ticket]
            .inputs
            .len(),
        2
    );
}

#[tokio::test]
async fn fresh_web_workspace_bootstraps_once() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: true });
    assert_eq!(f.drain().await, 1);
    let trace = f.trace();
    assert_eq!(
        trace
            .iter()
            .take_while(|step| step.kind == "preflight")
            .count(),
        9
    );
    assert_eq!(trace[9].kind, "launch");
    f.follow_up();
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls("node"), "--version\n--version\n");
    assert_eq!(
        f.calls("npm"),
        "--version\nci --ignore-scripts --no-audit --no-fund\n--version\n"
    );
    assert!(
        f.trace()
            .iter()
            .any(|step| step.detail.contains("Reusing existing"))
    );
    assert!(f.runtime.llm.0.lock().unwrap()[0].contains("cd web && npm run build"));
}

#[tokio::test]
async fn timeout_releases_worker_slot() {
    let mut f = Fixture::new(WorkspaceProfile::RustLocked {});
    f.mock("cargo", "exec sleep 30");
    let engine = f.runtime.engine.clone();
    let ticket = f.ticket.clone();
    let log = f.dir.join("worker-bin/cargo.log");
    let check_pending = async {
        while !log.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            engine.lock().unwrap().state.tickets[&ticket].assignments[0].status,
            AssignmentStatus::Pending
        );
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        let (count, ()) = tokio::join!(f.drain(), check_pending);
        assert_eq!(count, 0);
    })
    .await
    .unwrap();
    f.assert_blocked("timed out");
}

#[tokio::test]
async fn profile_adds_verification_commands() {
    let mut f = Fixture::new(WorkspaceProfile::RustLocked {});
    assert_eq!(f.drain().await, 1);
    assert_eq!(
        f.calls("cargo"),
        "--version\nmetadata --locked --format-version 1\n"
    );
    assert!(f.calls("npm").is_empty());
    let prompts = f.runtime.llm.0.lock().unwrap();
    assert!(prompts[0].contains("cargo test --locked"));
    assert!(!prompts[0].contains("npm run build"));
}

#[tokio::test]
async fn invalid_web_lock_and_failed_tool_block_without_leaking_output() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: false });
    let lock = f.prepare().await.join("web/package-lock.json");
    fs::write(&lock, "invalid").unwrap();
    assert_eq!(f.drain().await, 0);
    f.assert_blocked("web/package-lock.json");
    assert!(f.calls("cargo").is_empty());
    fs::write(lock, r#"{"lockfileVersion":3}"#).unwrap();
    f.mock("npm", "echo private-diagnostic >&2; exit 7");
    f.follow_up();
    assert_eq!(f.drain().await, 0);
    let trace = f.trace();
    let step = trace.last().unwrap();
    assert_eq!(step.kind, "preflight");
    assert!(step.detail.contains("npm --version"));
    assert!(!step.detail.contains("private-diagnostic"));
    assert!(f.runtime.llm.0.lock().unwrap().is_empty());
    assert_eq!(f.calls("npm"), "--version\n");

    f.mock("npm", "exit 0");
    f.follow_up();
    assert_eq!(f.drain().await, 1);
    let lessons = nexus::workers::lessons::list(&f.runtime.store, REPO).unwrap();
    // The lockfile was repaired on the second attempt. Only npm was repaired on the third.
    assert_eq!(lessons.len(), 2);
    assert!(lessons.iter().all(|l| (l.failures, l.successes) == (1, 1)));
    assert!(!json!(lessons).to_string().contains("private-diagnostic"));
    assert_eq!(f.calls("npm"), "--version\n--version\n");
}

async fn request(f: &Fixture, uri: &str, payload: Option<Value>) -> (StatusCode, Value) {
    let router = build_http_router(SharedAppState {
        config: f.runtime.config.clone(),
        engine: f.runtime.engine.clone(),
        store: f.runtime.store.clone(),
    });
    let request = match payload {
        Some(value) => Request::post(uri)
            .header("content-type", "application/json")
            .body(Body::from(value.to_string())),
        None => Request::get(uri).body(Body::empty()),
    }
    .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn config_updates_only_one_repository_and_rejects_custom_commands() {
    let mut f = Fixture::new(WorkspaceProfile::RustLocked {});
    assert_eq!(
        serde_json::from_value::<WorkspaceProfile>(json!({"profile":"rust-web"})).unwrap(),
        WorkspaceProfile::RustWeb { bootstrap: false }
    );
    let update =
        json!({"workspace_profiles":{"other/widget":{"profile":"rust-web","bootstrap":true}}});
    let (status, result) = request(&f, "/api/config", Some(update)).await;
    assert_eq!(status, StatusCode::OK);
    let profiles = json!({
        "acme/widget":{"profile":"rust-locked"},
        "other/widget":{"profile":"rust-web","bootstrap":true}
    });
    assert_eq!(result["config"]["workspace_profiles"], profiles);
    for rejected in [
        json!({"widget":{"profile":"rust-locked"}}),
        json!({"../widget":{"profile":"rust-locked"}}),
        json!({"acme/widget":{"profile":"custom"}}),
        json!({"acme/widget":{"profile":"rust-web","command":"something"}}),
        json!({"acme/widget":{"profile":"rust-locked","args":["something"]}}),
    ] {
        let (status, _) = request(
            &f,
            "/api/config",
            Some(json!({"workspace_profiles":rejected})),
        )
        .await;
        assert!(status.is_client_error(), "accepted {rejected}");
    }
    assert_eq!(
        request(&f, "/api/config", None).await.1["workspace_profiles"],
        profiles
    );
    let (_, overview) = request(&f, "/api/overview?toolchain=false", None).await;
    assert_eq!(overview["config"]["workspace_profiles"], profiles);
    let cfg = NexusConfig::load_or_default(&f.dir).unwrap();
    assert_eq!(
        cfg.workspace_profile("other/widget"),
        WorkspaceProfile::RustWeb { bootstrap: true }
    );
    assert_eq!(
        cfg.workspace_profile("third/widget"),
        WorkspaceProfile::Disabled {}
    );
    assert_eq!(f.drain().await, 1);
    assert!(f.calls("npm").is_empty());
    let (_, trace) = request(
        &f,
        &format!("/api/worker/trace?ticket_id={}", f.ticket),
        None,
    )
    .await;
    assert_eq!(trace["steps"][0]["kind"], "preflight");
}

#[tokio::test]
async fn stopping_during_a_probe_cancels_its_helpers_and_skips_bootstrap() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: true });
    f.mock(
        "cargo",
        r#"
(sleep 1; touch "$0.orphan") &
touch "$0.started"
wait"#,
    );
    let engine = f.runtime.engine.clone();
    let ticket = f.ticket.clone();
    let started = f.dir.join("worker-bin/cargo.started");
    let stop = async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine
            .lock()
            .unwrap()
            .stop_ticket(&ticket, "human stop", NOW)
            .unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (count, ()) = tokio::join!(f.drain(), stop);
        assert_eq!(count, 0);
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(!f.dir.join("worker-bin/cargo.orphan").exists());
    assert!(f.calls("npm").is_empty());
    assert!(f.runtime.llm.0.lock().unwrap().is_empty());
    let state = f.runtime.store.load_engine_state().unwrap().unwrap();
    let stopped = &state.tickets[&f.ticket];
    assert!(stopped.ended.as_ref().unwrap().by_person_stop);
    assert!(stopped.assignments[0].latest_report.is_none());
}

#[tokio::test]
async fn metadata_failure_skips_web_setup_and_does_not_recover_as_a_model_error() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: true });
    f.mock(
        "cargo",
        r#"if [ "$1" = metadata ]; then echo unknown_model >&2; exit 1; fi"#,
    );
    assert_eq!(f.drain().await, 0);
    f.assert_blocked("cargo metadata --locked");
    assert!(f.calls("node").is_empty());
    assert!(f.calls("npm").is_empty());
    assert!(!f.trace().last().unwrap().detail.contains("unknown_model"));
    let mut fallback = {
        let mut engine = f.runtime.engine.lock().unwrap();
        engine.state.accept_mode = Some(nexus::core::model::AcceptMode::Auto);
        engine.state.tickets[&f.ticket].current_target()
    };
    fallback.model = "mock-fallback".into();
    {
        let mut cfg = f.runtime.config.lock().unwrap();
        cfg.github.repos = vec![REPO.into()];
        cfg.proactive_rules[0].default_target = Some(fallback);
    }
    assert_eq!(f.drain().await, 0);
    assert_eq!(f.calls("cargo").lines().count(), 2);
}

#[tokio::test]
async fn web_profile_requires_explicit_bootstrap_and_rejects_a_symlinked_web_directory() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: false });
    let worktree = f.prepare().await;
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls("npm"), "--version\n");
    assert!(!worktree.join("web/node_modules").exists());
    fs::rename(worktree.join("web"), f.dir.join("outside")).unwrap();
    std::os::unix::fs::symlink(f.dir.join("outside"), worktree.join("web")).unwrap();
    f.runtime
        .config
        .lock()
        .unwrap()
        .workspace_profiles
        .insert(REPO.into(), WorkspaceProfile::RustWeb { bootstrap: true });
    f.follow_up();
    assert_eq!(f.drain().await, 0);
    assert_eq!(f.calls("npm"), "--version\n");
    assert!(!f.dir.join("outside/node_modules").exists());
    assert!(f.trace().last().unwrap().detail.contains("web/ directory"));
}

#[tokio::test]
async fn a_partial_npm_install_is_neither_reused_nor_overwritten() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: true });
    let worktree = f.prepare().await;
    f.mock(
        "npm",
        r#"
if [ "$1" = ci ]; then
    mkdir node_modules
    touch node_modules/partial
    exit 1
fi"#,
    );
    assert_eq!(f.drain().await, 0);
    f.assert_blocked("npm ci");
    f.follow_up();
    assert_eq!(f.drain().await, 0);
    assert!(f.trace().last().unwrap().detail.contains("did not finish"));
    assert!(worktree.join("web/node_modules/partial").exists());
    assert_eq!(f.calls("npm").matches("ci ").count(), 1);
    assert!(f.runtime.llm.0.lock().unwrap().is_empty());

    fs::rename(worktree.join("web/node_modules"), f.dir.join("partial")).unwrap();
    f.mock("npm", r#"if [ "$1" = ci ]; then mkdir node_modules; fi"#);
    f.follow_up();
    assert_eq!(f.drain().await, 1);
    f.follow_up();
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls("npm").matches("ci ").count(), 2);
    let lessons = nexus::workers::lessons::list(&f.runtime.store, REPO).unwrap();
    assert_eq!(lessons.len(), 1);
    assert_eq!((lessons[0].failures, lessons[0].successes), (2, 1));
    assert_eq!(lessons[0].evidence_assignment_ids.len(), 3);
    assert!(f.runtime.llm.0.lock().unwrap()[0].contains(&lessons[0].guidance));
}

#[test]
fn a_short_alias_requires_an_unambiguous_checkout() {
    let mut cfg = NexusConfig::default_with_state_dir(PathBuf::new());
    cfg.workspace_profiles
        .insert(REPO.into(), WorkspaceProfile::RustWeb { bootstrap: true });
    cfg.repositories.insert(REPO.into(), "a".into());
    cfg.repositories.insert("other/widget".into(), "b".into());
    cfg.repositories.insert("widget".into(), "b".into());
    assert!(!cfg.workspace_profile("widget").enabled());
    cfg.repositories.insert("widget".into(), "a".into());
    assert_eq!(cfg.workspace_profile("widget"), cfg.workspace_profile(REPO));
    cfg.repositories.insert("other/widget".into(), "a".into());
    assert!(!cfg.workspace_profile("widget").enabled());
    assert!(cfg.workspace_profile(REPO).enabled());
}

#[tokio::test]
async fn mismatched_worktree_blocks_before_any_setup_command() {
    let mut f = Fixture::new(WorkspaceProfile::RustWeb { bootstrap: true });
    let worktree = f.prepare().await;
    git(&worktree, &["switch", "-q", "-c", "unrelated"]);
    assert_eq!(f.drain().await, 0);
    assert!(f.calls("cargo").is_empty());
    assert!(f.calls("npm").is_empty());
    assert!(f.runtime.llm.0.lock().unwrap().is_empty());
    let state = f.runtime.store.load_engine_state().unwrap().unwrap();
    let ticket = &state.tickets[&f.ticket];
    let report = ticket.assignments[0].latest_report.as_ref().unwrap();
    assert_eq!(report.status, ReportStatus::Blocked);
    assert!(report.summary.contains("Cannot prepare"));
    assert!(ticket.inputs.iter().all(|input| !input.read_by_worker));
}
