//! Route-level checkpoint tests using actual linked worktrees, a local index and SQLite.

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ReportStatus, SourceKindId, TaskKind, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use nexus::workers::worktree::checkpoints::WorktreeCheckpoint;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-27T00:00:00Z";
const REPO: &str = "example/widget";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

// Construct history directly, with no remotes, hooks or external credentials.
fn record(dir: &Path, parent: Option<&str>) -> String {
    git(dir, &["add", "-A"]);
    let tree = git(dir, &["write-tree"]);
    let mut args = vec!["commit-tree", &tree, "-m", "fixture"];
    if let Some(oid) = parent {
        args.extend(["-p", oid]);
    }
    let oid = git(dir, &args);
    git(dir, &["update-ref", "HEAD", &oid]);
    oid
}

fn issue(engine: &mut Engine, number: &str) -> String {
    engine.receive_trigger(
        Trigger {
            id: number.into(),
            source_id: "github".into(),
            source_kind: SourceKindId::Github,
            external_id: number.into(),
            thread_key: format!("github:issue:{REPO}#{number}"),
            actor_id: "alice".into(),
            actor_is_bot: false,
            addressed_agent: true,
            text: "Fix widget".into(),
            reply_to_trigger_id: None,
            inline_target: None,
            reply_channel: None,
            at: NOW.into(),
            meta: Default::default(),
        },
        AdmissionStrength::Explicit,
    );
    let id = engine
        .accept_ticket(
            number,
            "Fix widget",
            Some(REPO.into()),
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            NOW,
        )
        .unwrap();
    engine.state.effects.clear();
    engine
        .record_worker_report(&id, ReportStatus::Waiting, "Paused", None, None, None, NOW)
        .unwrap();
    id
}

struct Fixture {
    root: PathBuf,
    dir: PathBuf,
    id: String,
    base: String,
    app: SharedAppState,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "nexus-checkpoints-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let repo = root.join("checkout");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("code"), "old\n").unwrap();
        fs::write(repo.join("deleted file"), "restore me\n").unwrap();
        fs::write(repo.join("image.bin"), [0, 255, 1]).unwrap();
        let base = record(&repo, None);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        let mut config = NexusConfig::default_with_state_dir(root.clone());
        config.repositories.insert(REPO.into(), repo.clone());
        let mut engine = Engine::new(config.worktree_root.to_string_lossy());
        let id = issue(&mut engine, "7");
        let ticket = &engine.state.tickets[&id];
        let branch = format!("agent/{}", ticket.short_name);
        let dir = PathBuf::from(&ticket.latest_assignment().unwrap().worktree_dir);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                dir.to_str().unwrap(),
            ],
        );
        let store = SqliteStore::open(&root.join("settings.sqlite")).unwrap();
        store.save_engine_state(&engine.state, NOW).unwrap();
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(engine)),
            config: Arc::new(Mutex::new(config)),
            store: Arc::new(store),
        };
        Self {
            root,
            dir,
            id,
            base,
            app,
        }
    }

    fn advance(&self) -> String {
        fs::write(self.dir.join("code"), "new\n").unwrap();
        fs::write(self.dir.join("added"), "new file\n").unwrap();
        fs::remove_file(self.dir.join("deleted file")).unwrap();
        fs::write(self.dir.join("image.bin"), [0, 255, 3, 4]).unwrap();
        record(&self.dir, Some(&self.base))
    }

    async fn request(&self, suffix: &str, body: Option<Value>, expected: StatusCode) -> Value {
        let path = format!("/api/tickets/{}/checkpoints{suffix}", self.id);
        let request = match body {
            Some(payload) => Request::post(&path)
                .header("Content-Type", "application/json")
                .body(Body::from(payload.to_string())),
            None => Request::get(&path).body(Body::empty()),
        }
        .unwrap();
        let response = build_http_router(self.app.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert_eq!(
            status,
            expected,
            "{path}: {}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn save(&self) -> WorktreeCheckpoint {
        let result = self
            .request(
                "",
                Some(json!({"description": "  Before handoff  "})),
                StatusCode::OK,
            )
            .await;
        serde_json::from_value(result["checkpoint"].clone()).unwrap()
    }

    async fn restore(&self, saved: &WorktreeCheckpoint, head: &str, expected: StatusCode) -> Value {
        self.request(
            &format!("/{}/restore", saved.id),
            Some(json!({"expected_head": head})),
            expected,
        )
        .await
    }

    fn reference(&self, saved: &WorktreeCheckpoint) -> String {
        format!("refs/nexus/checkpoints/{}/{}", self.id, saved.id)
    }

    fn assert_clean(&self, head: &str) {
        assert_eq!(git(&self.dir, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&self.dir, &["status", "--porcelain"]), "");
    }
}

#[tokio::test]
async fn checkpoint_survives_target_switch() {
    let mut f = Fixture::new();
    let saved = f.save().await;
    assert_eq!(saved.description, "Before handoff");
    assert_eq!(saved.ticket_id, f.id);
    assert_eq!(saved.commit_oid, f.base);
    assert_eq!(git(&f.dir, &["rev-parse", &f.reference(&saved)]), f.base);
    let next = {
        let mut engine = f.app.engine.lock().unwrap();
        let next = engine
            .switch_execution_target(
                &f.id,
                TaskKind::HardDebug.default_target(),
                "handoff",
                "",
                NOW,
            )
            .unwrap();
        engine
            .record_worker_report(
                &f.id,
                ReportStatus::Failed,
                "failed change",
                None,
                None,
                None,
                NOW,
            )
            .unwrap();
        f.app.store.save_engine_state(&engine.state, NOW).unwrap();
        next
    };
    assert_ne!(next, saved.assignment_id);
    f.app.store = Arc::new(SqliteStore::open(&f.root.join("settings.sqlite")).unwrap());
    *f.app.engine.lock().unwrap() =
        Engine::from_state(f.app.store.load_engine_state().unwrap().unwrap());
    let head = f.advance();
    let list = f.request("", None, StatusCode::OK).await;
    assert_eq!(list["assignment_id"], next);
    assert_eq!(list["checkpoints"], json!([saved]));
    f.request(
        &format!("/{}/restore", saved.id),
        Some(json!({
            "expected_head": head, "assignment_id": saved.assignment_id
        })),
        StatusCode::CONFLICT,
    )
    .await;
    f.restore(&saved, &head, StatusCode::OK).await;
    assert_eq!(
        git(&f.dir, &["write-tree"]),
        git(&f.dir, &["rev-parse", "HEAD^^{tree}"])
    );
}

#[tokio::test]
async fn restore_stages_previous_tree_without_moving_head() {
    let f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    let branch = git(&f.dir, &["symbolic-ref", "HEAD"]);
    let remote = format!(
        "refs/remotes/origin/{}",
        branch.strip_prefix("refs/heads/").unwrap()
    );
    git(&f.dir, &["update-ref", &remote, &head]);
    git(&f.dir, &["config", "diff.noprefix", "true"]);
    git(&f.dir, &["config", "diff.external", "false"]);
    let engine = f.app.engine.lock().unwrap().state.clone();
    let view = f
        .request(&format!("?compare={}", saved.id), None, StatusCode::OK)
        .await;
    assert_eq!(view["head_oid"], head);
    assert_eq!(view["comparison"]["files"].as_array().unwrap().len(), 4);
    assert_eq!(view["comparison"]["files"][0]["deletions"], 1);
    let result = f.restore(&saved, &head, StatusCode::OK).await;
    assert_eq!(result["staged"], true);
    assert_eq!(git(&f.dir, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&f.dir, &["symbolic-ref", "HEAD"]), branch);
    assert_eq!(git(&f.dir, &["rev-parse", &remote]), head);
    assert_eq!(
        git(&f.dir, &["write-tree"]),
        git(&f.dir, &["rev-parse", &format!("{}^{{tree}}", f.base)])
    );
    assert_eq!(git(&f.dir, &["diff", "--no-ext-diff", "--name-only"]), "");
    assert_eq!(fs::read(f.dir.join("image.bin")).unwrap(), [0, 255, 1]);
    assert_eq!(
        fs::read_to_string(f.dir.join("deleted file")).unwrap(),
        "restore me\n"
    );
    assert!(!f.dir.join("added").exists());
    let staged = f.request("?compare=staged", None, StatusCode::OK).await;
    assert_eq!(staged["comparison"], view["comparison"]);
    assert_eq!(staged["can_restore"], false);
    assert_eq!(f.app.engine.lock().unwrap().state, engine);
}

#[tokio::test]
async fn dirty_worktree_refuses_restore() {
    let f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    for kind in ["untracked", "unstaged", "staged"] {
        let path = f.dir.join(if kind == "untracked" {
            "private"
        } else {
            "code"
        });
        fs::write(&path, "local edit").unwrap();
        if kind == "staged" {
            git(&f.dir, &["add", "code"]);
        }
        let index = git(&f.dir, &["write-tree"]);
        f.restore(&saved, &head, StatusCode::CONFLICT).await;
        f.request(
            "",
            Some(json!({"description": "dirty"})),
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(fs::read_to_string(&path).unwrap(), "local edit");
        assert_eq!(git(&f.dir, &["write-tree"]), index);
        assert_eq!(git(&f.dir, &["rev-parse", "HEAD"]), head);
        if kind == "untracked" {
            fs::remove_file(path).unwrap();
        }
    }
    let list = f.request("", None, StatusCode::OK).await;
    assert_eq!(list["checkpoints"], json!([saved]));
    assert_eq!(list["clean"], false);
}

#[tokio::test]
async fn running_assignment_rejects_restore() {
    let f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    for (status, interrupted) in [
        (AssignmentStatus::Running, false),
        (AssignmentStatus::Pending, false),
        (AssignmentStatus::Ended, true),
    ] {
        {
            let mut engine = f.app.engine.lock().unwrap();
            let latest = engine
                .state
                .tickets
                .get_mut(&f.id)
                .unwrap()
                .latest_assignment_mut()
                .unwrap();
            latest.status = status;
            latest.interrupted_by_restart = interrupted;
        }
        f.restore(&saved, &head, StatusCode::CONFLICT).await;
        f.assert_clean(&head);
    }
    {
        let mut engine = f.app.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.id).unwrap();
        ticket
            .latest_assignment_mut()
            .unwrap()
            .interrupted_by_restart = false;
        ticket.origin_thread_key = "web:general:1".into();
    }
    f.restore(&saved, &head, StatusCode::BAD_REQUEST).await;
    f.assert_clean(&head);
}

#[tokio::test]
async fn foreign_checkpoint_is_rejected() {
    let mut f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    let other = issue(&mut f.app.engine.lock().unwrap(), "8");
    let original = std::mem::replace(&mut f.id, other);
    f.restore(&saved, &head, StatusCode::NOT_FOUND).await;
    // Even a copied SQLite entry must not authorize a different ticket's ref.
    f.app
        .store
        .set_setting(&format!("checkpoints/{}", f.id), &json!([saved]), NOW)
        .unwrap();
    f.restore(&saved, &head, StatusCode::CONFLICT).await;
    f.id = original;
    // Same ticket but the private ref was changed outside Nexus.
    git(&f.dir, &["update-ref", &f.reference(&saved), &head]);
    f.restore(&saved, &head, StatusCode::CONFLICT).await;
    f.assert_clean(&head);
}

#[tokio::test]
async fn stale_head_wrong_branch_and_unrelated_history_are_rejected() {
    let f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    let stale = f.restore(&saved, &f.base, StatusCode::CONFLICT).await;
    assert!(stale["error"].as_str().unwrap().contains("HEAD"));
    f.assert_clean(&head);
    let branch = git(&f.dir, &["branch", "--show-current"]);
    git(&f.dir, &["switch", "-q", "-c", "other"]);
    f.restore(&saved, &head, StatusCode::CONFLICT).await;
    f.assert_clean(&head);
    git(&f.dir, &["switch", "-q", &branch]);
    let unrelated = record(&f.dir, None);
    let failure = f.restore(&saved, &unrelated, StatusCode::CONFLICT).await;
    assert!(failure["error"].as_str().unwrap().contains("ancestor"));
    f.assert_clean(&unrelated);
}

#[tokio::test]
async fn history_prunes_old_refs_and_rolls_back_an_unsaved_ref() {
    let f = Fixture::new();
    let mut latest = Vec::new();
    for _ in 0..11 {
        latest.insert(0, f.save().await);
    }
    let expired = latest.pop().unwrap();
    let refs = || {
        git(
            &f.dir,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/nexus/checkpoints/",
            ],
        )
    };
    let retained = refs();
    assert_eq!(retained.lines().count(), 10);
    assert!(!retained.contains(&expired.id));
    f.restore(&expired, &f.base, StatusCode::NOT_FOUND).await;
    rusqlite::Connection::open(f.root.join("settings.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_save BEFORE UPDATE ON runtime_settings
         BEGIN SELECT RAISE(ABORT, 'failed write'); END;",
        )
        .unwrap();
    f.request(
        "",
        Some(json!({"description": "will fail"})),
        StatusCode::INTERNAL_SERVER_ERROR,
    )
    .await;
    let list = f.request("", None, StatusCode::OK).await;
    assert_eq!(list["checkpoints"], json!(latest));
    assert_eq!(refs(), retained);
    f.assert_clean(&f.base);
}

#[tokio::test]
async fn runtime_reserves_the_worktree_until_the_worker_exits() {
    struct Probe<'a>(&'a Fixture, &'a WorktreeCheckpoint, &'a str);
    impl LlmClient for Probe<'_> {
        async fn complete(
            &self,
            _: &LlmCompletionRequest,
        ) -> anyhow::Result<LlmCompletionResponse> {
            let Probe(f, saved, head) = self;
            // Simulate a callback ending the assignment before its worker exits.
            f.app
                .engine
                .lock()
                .unwrap()
                .record_worker_report(
                    &f.id,
                    ReportStatus::Waiting,
                    "exiting",
                    None,
                    None,
                    None,
                    NOW,
                )
                .unwrap();
            let result = f.restore(saved, head, StatusCode::CONFLICT).await;
            assert!(result["error"].as_str().unwrap().contains("in use"));
            f.assert_clean(head);
            Ok(LlmCompletionResponse {
                content: "Done".into(),
                tool_calls: vec![],
            })
        }
    }
    let f = Fixture::new();
    let saved = f.save().await;
    let head = f.advance();
    f.app
        .engine
        .lock()
        .unwrap()
        .switch_execution_target(
            &f.id,
            TaskKind::QuickCode.default_target(),
            "retry",
            "",
            NOW,
        )
        .unwrap();
    let mut runtime = NexusRuntime::new(
        f.app.engine.clone(),
        f.app.store.clone(),
        f.app.config.clone(),
        HeuristicJevClassifier,
        Probe(&f, &saved, &head),
    )
    .unwrap();
    runtime
        .drain_effects(&mut RuntimeTickSummary::default(), NOW)
        .await
        .unwrap();
    assert_eq!(runtime.slots.active_count(), 0);
    f.restore(&saved, &head, StatusCode::OK).await;
}

#[tokio::test]
async fn apply_check_protects_an_ignored_file_in_the_restore_path() {
    let f = Fixture::new();
    let saved = f.save().await;
    fs::write(f.dir.join(".gitignore"), "deleted file\n").unwrap();
    let head = f.advance();
    // Git status reports a clean tree, but re-adding this path would lose local data.
    let collision = f.dir.join("deleted file");
    fs::write(&collision, "keep this").unwrap();
    f.assert_clean(&head);
    f.restore(&saved, &head, StatusCode::CONFLICT).await;
    assert_eq!(fs::read_to_string(collision).unwrap(), "keep this");
    f.assert_clean(&head);
}

#[tokio::test]
async fn truncated_preview_still_restores_the_entire_commit() {
    let f = Fixture::new();
    let saved = f.save().await;
    fs::write(f.dir.join("big"), "long line\n".repeat(20_000)).unwrap();
    let head = f.advance();
    let preview = f
        .request(&format!("?compare={}", saved.id), None, StatusCode::OK)
        .await;
    assert_eq!(preview["comparison"]["truncated"], true);
    f.restore(&saved, &head, StatusCode::OK).await;
    assert!(!f.dir.join("big").exists());
    assert_eq!(
        git(&f.dir, &["write-tree"]),
        git(
            &f.dir,
            &["rev-parse", &format!("{}^{{tree}}", saved.commit_oid)]
        )
    );
}
