use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexus::config::NexusConfig;
use nexus::core::engine::{Engine, EngineState};
use nexus::core::model::{AdmissionStrength, AssignmentStatus, EffectKind, ReportStatus, TaskKind};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::effects::pop_next_effect_at;
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T01:00:00Z";
const REPO: &str = "acme/widget";
const API: &str = "/api/team-dispatches";
const PR_A: &str = "github:pr:acme/widget#41";
const PR_B: &str = "github:pr:acme/widget#42";

fn plan() -> Value {
    json!({
        "request_id": "release",
        "repo": REPO,
        "specialists": [
            {"brief":"Schema work", "preset_id":"issue_worker"},
            {"brief":"Client work", "preset_id":"quick_code"}
        ],
        "integration": {"brief":"Check compatibility", "preset_id":"quick_code"}
    })
}

struct Fixture {
    dir: PathBuf,
    app: SharedAppState,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("nexus-team-{}", getrandom::u64().unwrap()));
        let mut cfg = NexusConfig::default_with_state_dir(dir.clone());
        cfg.github.repos = vec![REPO.into()];
        cfg.repositories.insert(REPO.into(), dir.join("checkout"));
        let mut target = TaskKind::QuickCode.default_target();
        target.model = "local-worker".into();
        cfg.proactive_rules[0].default_target = Some(target);
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(Engine::new(cfg.worktree_root.to_string_lossy()))),
            store: Arc::new(SqliteStore::open(&dir.join("state.db")).unwrap()),
            config: Arc::new(Mutex::new(cfg)),
        };
        Self { dir, app }
    }

    async fn request(&self, path: &str, payload: Option<Value>, status: StatusCode) -> Value {
        let req = match payload {
            Some(value) => Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(value.to_string())),
            None => Request::get(path).body(Body::empty()),
        }
        .unwrap();
        let response = build_http_router(self.app.clone())
            .oneshot(req)
            .await
            .unwrap();
        let actual = response.status();
        let data: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(actual, status, "{data}");
        if path == API {
            assert_eq!(data["ok"], status.is_success(), "{data}");
        }
        data
    }

    async fn dispatch(&self) -> Value {
        self.request(API, Some(plan()), StatusCode::OK).await
    }

    fn snapshot(&self) -> EngineState {
        self.app.store.load_engine_state().unwrap().unwrap()
    }

    fn runtime(&self) -> NexusRuntime<HeuristicJevClassifier, Worker> {
        // The only remote is this temporary repository. Worktree setup stays offline.
        let dir = self.dir.join("checkout");
        fs::create_dir(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&dir)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        let tree = git(&["write-tree"]);
        let head = git(&["commit-tree", &tree, "-m", "fixture"]);
        git(&["update-ref", "refs/heads/main", &head]);
        git(&["remote", "add", "origin", "."]);
        NexusRuntime::new(
            self.app.engine.clone(),
            self.app.store.clone(),
            self.app.config.clone(),
            HeuristicJevClassifier,
            Worker::default(),
        )
        .unwrap()
    }
}

#[tokio::test]
async fn dispatch_creates_two_runnable_roots_and_one_join() {
    let f = Fixture::new();
    let overview = f
        .request("/api/overview?toolchain=false", None, StatusCode::OK)
        .await;
    let presets = &overview["team_dispatch_presets"];
    assert_eq!(presets.as_object().unwrap().len(), 4);
    assert_eq!(
        presets["quick_code"],
        json!(TaskKind::QuickCode.default_target())
    );
    let mut body = plan();
    body["specialists"][1]["preset_id"] = json!("deep_refactor");
    body["integration"]["preset_id"] = json!("hard_debug");
    let receipt = f.request(API, Some(body), StatusCode::OK).await;
    let mut engine = Engine::from_state(f.snapshot());
    assert_eq!(engine.state, f.app.engine.lock().unwrap().state);
    let team = engine.state.team_dispatches["release"].clone();
    assert_eq!(receipt["specialist_ids"], json!(team.specialist_ids));
    assert_eq!(receipt["integration_id"], team.integration_id);
    assert_eq!(receipt["request_id"], "release");
    assert_eq!(engine.state.tickets.len(), 3);
    assert_eq!(engine.state.dependencies.len(), 1);
    assert_eq!(
        engine.state.dependencies[&team.integration_id].prerequisite_ids,
        BTreeSet::from(team.specialist_ids.clone())
    );
    let expected = [
        f.app
            .config
            .lock()
            .unwrap()
            .github_issue_worker()
            .unwrap()
            .clone(),
        TaskKind::DeepRefactor.default_target(),
        TaskKind::HardDebug.default_target(),
    ];
    for (name, target) in ["issue_worker", "deep_refactor", "hard_debug"]
        .iter()
        .zip(&expected)
    {
        assert_eq!(presets[name], json!(target));
    }
    let mut threads = BTreeSet::new();
    let mut assignments = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for (id, target) in team
        .specialist_ids
        .iter()
        .chain([&team.integration_id])
        .zip(expected)
    {
        let t = &engine.state.tickets[id];
        let assignment = &t.assignments[0];
        assert_eq!(t.mandate.strength, AdmissionStrength::Explicit);
        assert_eq!(t.mandate.source_id, "web-workspace");
        assert_eq!(t.repo.as_deref(), Some(REPO));
        assert_eq!(t.team_dispatch_id.as_deref(), Some("release"));
        assert_eq!(assignment.status, AssignmentStatus::Pending);
        assert_eq!(assignment.target, target);
        assert!(threads.insert(&t.origin_thread_key));
        assert!(assignments.insert(&assignment.id));
        assert!(paths.insert(&assignment.worktree_dir));
        let thread = &engine.state.threads[&t.origin_thread_key];
        assert!(thread.queued_trigger_ids.is_empty());
        assert_eq!(
            engine.state.decisions[&thread.decision_ids[0]]
                .target
                .as_ref(),
            Some(&target)
        );
    }
    assert_eq!(engine.state.effects.len(), 3);
    for id in team.specialist_ids {
        assert!(matches!(pop_next_effect_at(&mut engine, 0).unwrap().kind,
            EffectKind::LaunchAssignment { ticket_id, .. } if ticket_id == id));
    }
    assert!(pop_next_effect_at(&mut engine, i64::MAX).is_none());
    assert_eq!(engine.state.effects.len(), 1);
    assert!(matches!(&engine.state.effects[0].kind,
        EffectKind::LaunchAssignment { ticket_id, .. } if ticket_id == &team.integration_id));
}

#[tokio::test]
async fn failed_save_leaves_no_partial_team() {
    let f = Fixture::new();
    let before = f.app.engine.lock().unwrap().state.clone();
    f.app.store.save_engine_state(&before, NOW).unwrap();
    let db = rusqlite::Connection::open(f.dir.join("state.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_team BEFORE UPDATE ON engine_state
        BEGIN SELECT RAISE(ABORT, 'checkpoint rejected'); END;",
    )
    .unwrap();
    f.request(API, Some(plan()), StatusCode::INTERNAL_SERVER_ERROR)
        .await;
    assert_eq!(f.app.engine.lock().unwrap().state, before);
    assert_eq!(f.snapshot(), before);
    db.execute_batch("DROP TRIGGER reject_team").unwrap();
    f.dispatch().await;
    assert_eq!(f.snapshot().tickets.len(), 3);
}

#[tokio::test]
async fn retry_after_reload_returns_same_team() {
    let mut f = Fixture::new();
    let mut legacy = serde_json::to_value(&f.app.engine.lock().unwrap().state).unwrap();
    legacy.as_object_mut().unwrap().remove("team_dispatches");
    assert!(
        serde_json::from_value::<EngineState>(legacy)
            .unwrap()
            .team_dispatches
            .is_empty()
    );

    let mut spaced = plan();
    spaced["request_id"] = json!(" release ");
    spaced["repo"] = json!(" acme/widget ");
    spaced["specialists"][0]["brief"] = json!("  Schema work\n");
    spaced["integration"]["preset_id"] = json!(" quick_code ");
    let receipt = f.request(API, Some(spaced), StatusCode::OK).await;
    let saved = f.snapshot();
    assert_eq!(
        serde_json::to_value(&saved.team_dispatches["release"].request).unwrap(),
        plan()
    );
    f.app.engine = Arc::new(Mutex::new(Engine::from_state(saved.clone())));
    f.app.config.lock().unwrap().proactive_rules.clear();
    f.app.config.lock().unwrap().github.repos.clear();
    assert_eq!(f.dispatch().await, receipt);
    for (path, change) in [
        ("/specialists/1/brief", "Different client"),
        ("/integration/preset_id", "hard_debug"),
        ("/repo", "acme/other"),
    ] {
        let mut changed = plan();
        *changed.pointer_mut(path).unwrap() = json!(change);
        f.request(API, Some(changed), StatusCode::CONFLICT).await;
    }
    assert_eq!(f.snapshot(), saved);
    assert_eq!(f.app.engine.lock().unwrap().state, saved);
}

#[tokio::test]
async fn only_complete_plans_for_watched_configured_repos_and_allowed_presets() {
    let f = Fixture::new();
    let before = f.app.engine.lock().unwrap().state.clone();
    let invalid = |body| f.request(API, Some(body), StatusCode::BAD_REQUEST);
    for path in [
        "/request_id",
        "/specialists/0/brief",
        "/specialists/1/brief",
        "/integration/brief",
    ] {
        let mut body = plan();
        *body.pointer_mut(path).unwrap() = json!(" \n ");
        invalid(body).await;
    }
    for count in [1, 3] {
        let mut body = plan();
        body["specialists"] = json!(vec![body["specialists"][0].clone(); count]);
        invalid(body).await;
    }
    for preset in ["gws_workspace", "made_up"] {
        let mut body = plan();
        body["integration"]["preset_id"] = json!(preset);
        invalid(body).await;
    }
    let mut body = plan();
    body["specialists"][1]["target"] = json!(TaskKind::HardDebug.default_target());
    invalid(body).await;
    f.app.config.lock().unwrap().proactive_rules.clear();
    invalid(plan()).await;
    let mut valid = plan();
    valid["specialists"][0]["preset_id"] = json!("quick_code");
    f.app.config.lock().unwrap().github.repos.clear();
    invalid(valid.clone()).await;
    f.app.config.lock().unwrap().github.repos.push(REPO.into());
    f.app.config.lock().unwrap().repositories.clear();
    invalid(valid).await;
    assert_eq!(f.app.engine.lock().unwrap().state, before);
    assert!(f.app.store.load_engine_state().unwrap().is_none());
}

#[derive(Default)]
struct Worker {
    prompts: Mutex<Vec<String>>,
}

impl LlmClient for Worker {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        let prompt = &request.messages[1].content;
        self.prompts.lock().unwrap().push(prompt.clone());
        let arguments = if prompt.contains("Check compatibility") {
            json!({"status":"ready","summary":"Compatible"})
        } else {
            let pr = if prompt.contains("Schema work") {
                PR_A
            } else {
                PR_B
            };
            json!({
                "status":"ready", "summary":"Private implementation notes",
                "pull_request_thread_key":pr, "pull_request_url":"https://github.com/acme/untrusted/pull/999"
            })
        };
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "result".into(),
                name: "worker_report".into(),
                arguments,
            }],
        })
    }
}

async fn drain(runtime: &mut NexusRuntime<HeuristicJevClassifier, Worker>) -> usize {
    let mut tick = RuntimeTickSummary::default();
    runtime.drain_effects(&mut tick, NOW).await.unwrap();
    tick.launched_assignments
}

#[tokio::test]
async fn integrator_receives_both_merged_prs() {
    let f = Fixture::new();
    f.dispatch().await;
    let team = f.snapshot().team_dispatches["release"].clone();
    let mut runtime = f.runtime();
    assert_eq!(drain(&mut runtime).await, 2);
    {
        let prompts = runtime.llm.prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2);
        for prompt in prompts.iter() {
            assert!(prompt.contains("report only that owned PR"));
            assert!(prompt.contains("github:pr:acme/widget#N"));
            assert!(!prompt.contains("Check compatibility"));
        }
    }
    let saved = f.snapshot();
    let join_dir = Path::new(&saved.tickets[&team.integration_id].assignments[0].worktree_dir);
    assert!(!join_dir.exists());
    assert!(
        fs::read_to_string(f.dir.join("MEMORY.md"))
            .unwrap()
            .contains("Private implementation notes")
    );
    let progress = format!("/api/tickets/{}/dependencies", team.integration_id);
    assert_eq!(drain(&mut runtime).await, 0);
    {
        let mut eng = f.app.engine.lock().unwrap();
        let other = "github:pr:acme/widget#98";
        eng.bind_pull_request(&team.specialist_ids[0], other, false);
        eng.thread_closed(other, "merged", NOW);
        eng.thread_closed(PR_B, "merged", NOW);
    }
    assert_eq!(drain(&mut runtime).await, 0);
    let view = f.request(&progress, None, StatusCode::OK).await;
    assert_eq!(
        view["progress"],
        json!({"state":"waiting","satisfied":1,"total":2})
    );
    assert!(!join_dir.exists());
    f.app
        .engine
        .lock()
        .unwrap()
        .thread_closed(PR_A, "merged", NOW);
    assert_eq!(drain(&mut runtime).await, 1);
    assert!(join_dir.join(".git").exists());
    f.app
        .engine
        .lock()
        .unwrap()
        .thread_closed(PR_A, "merged", NOW);
    assert_eq!(drain(&mut runtime).await, 0);
    assert_eq!(
        f.request(&progress, None, StatusCode::OK).await["progress"]["state"],
        "satisfied"
    );
    assert!(f.snapshot().effects.is_empty());
    let prompts = runtime.llm.prompts.lock().unwrap();
    assert_eq!(prompts.len(), 3);
    let prompt = &prompts[2];
    assert!(prompt.contains("Check compatibility"));
    for (id, key) in team.specialist_ids.iter().zip([PR_A, PR_B]) {
        assert!(prompt.contains(&format!("`{id}` [{key}]")), "{prompt}");
    }
    for private in [
        "Schema work",
        "Client work",
        "Private implementation notes",
        "untrusted",
        "#98",
    ] {
        assert!(
            !prompt.contains(private),
            "{private} entered integration prompt"
        );
    }
}

#[tokio::test]
async fn unmerged_missing_foreign_or_reused_pr_keeps_join_queued() {
    let f = Fixture::new();
    f.dispatch().await;
    let saved = f.snapshot();
    let team = &saved.team_dispatches["release"];
    for (pr, outcome, reason) in [
        (Some(PR_B), "closed", "closed_without_merge"),
        (None, "merged", "no_owned_pr"),
        (
            Some("github:pr:acme/other#42"),
            "merged",
            "repository_mismatch",
        ),
        (Some("github:pr:acme/widget#0"), "merged", "invalid_pr"),
        (Some(PR_A), "merged", "duplicate_pr"),
    ] {
        let mut engine = Engine::from_state(saved.clone());
        for (id, key) in team.specialist_ids.iter().zip([Some(PR_A), pr]) {
            assert!(matches!(pop_next_effect_at(&mut engine, 0).unwrap().kind,
                EffectKind::LaunchAssignment { ticket_id, .. } if ticket_id == *id));
            engine
                .record_worker_report(
                    id,
                    ReportStatus::Ready,
                    "Done",
                    None,
                    key.map(str::to_owned),
                    None,
                    NOW,
                )
                .unwrap();
        }
        let drain_outbox = |engine: &mut Engine| {
            while let Some(effect) = pop_next_effect_at(engine, i64::MAX) {
                assert!(
                    matches!(effect.kind, EffectKind::SendOutbox { .. }),
                    "{reason}"
                );
            }
        };
        drain_outbox(&mut engine);
        engine.thread_closed(PR_A, "merged", NOW);
        drain_outbox(&mut engine);
        if let Some(pr) = pr {
            engine.thread_closed(pr, outcome, NOW);
            drain_outbox(&mut engine);
        }
        assert!(
            engine
                .state
                .prerequisites(&team.integration_id)
                .any(|p| p.reason == reason)
        );
        assert_eq!(engine.state.effects.len(), 1);
        assert_eq!(engine.state.effects[0].attempts, 0);
    }
}

#[tokio::test]
async fn all_three_launches_require_the_selected_checkout() {
    for remove_before_join in [false, true] {
        let f = Fixture::new();
        f.dispatch().await;
        let team = f.snapshot().team_dispatches["release"].clone();
        let mut runtime = f.runtime();
        if remove_before_join {
            assert_eq!(drain(&mut runtime).await, 2);
            let mut eng = f.app.engine.lock().unwrap();
            eng.thread_closed(PR_A, "merged", NOW);
            eng.thread_closed(PR_B, "merged", NOW);
        }
        {
            let mut cfg = f.app.config.lock().unwrap();
            let path = cfg.repositories.remove(REPO).unwrap();
            cfg.repositories.insert("acme/other".into(), path);
            cfg.default_repo = Some("acme/other".into());
        }
        assert_eq!(drain(&mut runtime).await, 0);
        let saved = f.snapshot();
        let blocked = if remove_before_join {
            vec![team.integration_id]
        } else {
            team.specialist_ids.to_vec()
        };
        for id in blocked {
            let attempt = &saved.tickets[&id].assignments[0];
            let report = attempt.latest_report.as_ref().unwrap();
            assert_eq!(report.status, ReportStatus::Blocked);
            assert!(report.summary.contains(REPO));
            assert!(!Path::new(&attempt.worktree_dir).exists());
        }
    }
}

#[tokio::test]
async fn rehearsal_runs_the_merge_gate_without_mutating_any_live_state() {
    let f = Fixture::new();
    f.dispatch().await;
    let before = f.snapshot();
    for first in ["open", "merged", "closed"] {
        for second in ["open", "merged", "closed"] {
            let path = format!("{API}/rehearsal?first={first}&second={second}");
            let result = f.request(&path, None, StatusCode::OK).await;
            let satisfied = usize::from(first == "merged") + usize::from(second == "merged");
            let state = if first == "closed" || second == "closed" {
                "failed"
            } else if satisfied == 2 {
                "satisfied"
            } else {
                "waiting"
            };
            assert_eq!(
                result,
                json!({"progress": {"state":state, "satisfied":satisfied, "total":2}})
            );
            assert_eq!(f.snapshot(), before);
            assert_eq!(f.app.engine.lock().unwrap().state, before);
        }
    }
}
