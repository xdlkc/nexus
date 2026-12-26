//! Exercise the review endpoints against local Git worktrees and SQLite.

use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, DiffSnapshot, EffectKind, ReportStatus, SourceKindId,
    TaskKind, TicketInputKind, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::workers::dispatcher::build_worker_prompt;
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const NOW: &str = "2026-12-01T12:00:00Z";
const REPO: &str = "example/widget";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Review",
            "-c",
            "user.email=review@example.test",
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

// Create fixture history entirely locally, without remotes or hooks.
fn record_tree(dir: &Path, parent: Option<&str>) -> String {
    git(dir, &["add", "."]);
    let tree = git(dir, &["write-tree"]);
    let mut args = vec!["commit-tree", &tree, "-m", "fixture"];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    let oid = git(dir, &args);
    git(dir, &["update-ref", "HEAD", &oid]);
    oid
}

struct Fixture {
    root: PathBuf,
    dir: PathBuf,
    base: String,
    id: String,
    app: SharedAppState,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Fixture {
    async fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "nexus-review-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let checkout = root.join("repo");
        fs::create_dir(&checkout).unwrap();
        git(&checkout, &["init", "-q", "-b", "trunk"]);
        fs::write(checkout.join("code.rs"), "before\noriginal\nafter\n").unwrap();
        fs::write(
            checkout.join("lines"),
            format!("first\n{}last\n", "same\n".repeat(12)),
        )
        .unwrap();
        fs::write(checkout.join(".gitignore"), "ignored\n").unwrap();
        fs::write(checkout.join(".gitattributes"), "*.rs diff=review\n").unwrap();
        let base = record_tree(&checkout, None);

        let mut config = NexusConfig::default_with_state_dir(root.clone());
        config
            .repositories
            .insert(REPO.to_owned(), checkout.clone());
        let mut engine = Engine::new(config.worktree_root.to_string_lossy());
        engine.receive_trigger(
            Trigger {
                id: "issue".into(),
                source_id: "github".into(),
                source_kind: SourceKindId::Github,
                external_id: "7".into(),
                thread_key: format!("github:issue:{REPO}#7"),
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
                "issue",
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
        let ticket = &engine.state.tickets[&id];
        let branch = format!("agent/{}", ticket.short_name);
        let dir = PathBuf::from(&ticket.latest_assignment().unwrap().worktree_dir);
        git(
            &checkout,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                dir.to_str().unwrap(),
            ],
        );
        fs::write(dir.join("code.rs"), "before\ncommitted\nafter\n").unwrap();
        record_tree(&dir, Some(&base));

        // The remote default has advanced separately. Its changes must not
        // appear in the review as deletions on the issue branch.
        fs::write(checkout.join("remote-only"), "upstream\n").unwrap();
        let tip = record_tree(&checkout, Some(&base));
        git(
            &checkout,
            &["update-ref", "refs/remotes/origin/trunk", &tip],
        );
        git(
            &checkout,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );

        let store = SqliteStore::open(&root.join("review.sqlite")).unwrap();
        store.save_engine_state(&engine.state, NOW).unwrap();
        let app = SharedAppState {
            config: Arc::new(Mutex::new(config)),
            engine: Arc::new(Mutex::new(engine)),
            store: Arc::new(store),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/tickets/{id}", listener.local_addr().unwrap());
        let router = build_http_router(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            root,
            dir,
            base,
            id,
            app,
            url,
            server,
        }
    }

    async fn get(&self) -> Response {
        reqwest::get(format!("{}/diff", self.url)).await.unwrap()
    }

    async fn diff(&self) -> DiffSnapshot {
        let result = self.get().await;
        assert!(
            result.status().is_success(),
            "{}",
            result.text().await.unwrap()
        );
        result.json().await.unwrap()
    }

    async fn review(&self) -> Value {
        let diff = self.diff().await;
        json!({
            "assignment_id": diff.assignment_id,
            "revision": diff.revision,
            "request_id": "review-1",
            "path": "code.rs",
            "new_line": 2,
            "comment": "Handle empty widgets",
        })
    }

    async fn post(&self, body: &Value) -> Response {
        reqwest::Client::new()
            .post(format!("{}/rework", self.url))
            .json(body)
            .send()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn diff_includes_commits_and_unstaged_edits() {
    let f = Fixture::new().await;
    for driver in [
        "diff.external",
        "diff.review.command",
        "diff.review.textconv",
    ] {
        git(&f.dir, &["config", driver, "false"]);
    }
    let name = "staged \t变更.txt";
    fs::write(f.dir.join(name), "staged\n").unwrap();
    fs::write(f.dir.join("image.bin"), [0, 1, 2]).unwrap();
    git(&f.dir, &["add", "."]);
    fs::write(f.dir.join("code.rs"), "before\ncommitted\nafter\nunstaged").unwrap();
    fs::write(f.dir.join("local note"), "private contents").unwrap();
    fs::write(f.dir.join("ignored"), "ignored").unwrap();

    let diff = f.diff().await;
    assert_eq!(diff.base_oid, f.base);
    assert_eq!(diff.head_oid, git(&f.dir, &["rev-parse", "HEAD"]));
    assert!(!diff.truncated);
    assert_eq!(diff.files.len(), 4);
    let file = |path: &str| diff.files.iter().find(|file| file.path == path).unwrap();
    assert!(file("image.bin").binary && file("image.bin").hunks.is_empty());
    assert!(file("local note").untracked && file("local note").hunks.is_empty());
    assert!(
        !serde_json::to_string(&diff)
            .unwrap()
            .contains("private contents")
    );
    assert_eq!(file(name).hunks[0].lines[0].text, "staged");
    let code = file("code.rs");
    assert_eq!((code.additions, code.deletions), (2, 1));
    let lines = &code.hunks[0].lines;
    assert_eq!(
        lines
            .iter()
            .map(|l| (l.old_line, l.new_line))
            .collect::<Vec<_>>(),
        [
            (Some(1), Some(1)),
            (Some(2), None),
            (None, Some(2)),
            (Some(3), Some(3)),
            (None, Some(4)),
            (None, None)
        ]
    );
    assert_eq!(lines[2].text, "committed");
    assert_eq!(lines[4].text, "unstaged");
    assert_eq!(diff, f.diff().await);
    fs::write(f.dir.join("image.bin"), [0, 3, 4, 5]).unwrap();
    assert_ne!(diff.revision, f.diff().await.revision);
}

#[tokio::test]
async fn separated_hunks_preserve_new_side_offsets_and_resume_pending_once() {
    let f = Fixture::new().await;
    git(
        &f.dir,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    git(&f.dir, &["update-ref", "refs/remotes/origin/main", &f.base]);
    fs::write(
        f.dir.join("lines"),
        format!("first\ninserted\n{}new end\n", "same\n".repeat(12)),
    )
    .unwrap();
    fs::remove_file(f.dir.join(".gitignore")).unwrap();

    let diff = f.diff().await;
    let file = diff.files.iter().find(|file| file.path == "lines").unwrap();
    assert_eq!(file.hunks.len(), 2);
    let last = file.hunks[1].lines.last().unwrap();
    assert_eq!((last.old_line, last.new_line), (None, Some(15)));
    let mut review = f.review().await;
    review["path"] = json!("lines");
    review["new_line"] = json!(15);
    assert!(f.post(&review).await.status().is_success());
    review["request_id"] = json!("review-2");
    review["new_line"] = json!(2);
    assert!(f.post(&review).await.status().is_success());
    let state = f.app.store.load_engine_state().unwrap().unwrap();
    let ticket = &state.tickets[&f.id];
    assert_eq!(ticket.assignments.len(), 1);
    assert_eq!(ticket.inputs.len(), 3);
    assert_eq!(state.effects.len(), 1);
}

#[tokio::test]
async fn rejects_unrelated_git_checkout() {
    let f = Fixture::new().await;
    let review = f.review().await;
    let foreign = f.root.join("foreign");
    fs::create_dir(&foreign).unwrap();
    git(&foreign, &["init", "-q"]);
    f.app
        .config
        .lock()
        .unwrap()
        .repositories
        .insert(REPO.into(), foreign);
    assert_eq!(f.get().await.status(), StatusCode::CONFLICT);
    assert_eq!(f.post(&review).await.status(), StatusCode::CONFLICT);

    f.app
        .config
        .lock()
        .unwrap()
        .repositories
        .insert(REPO.into(), f.root.join("repo"));
    git(&f.dir, &["switch", "-q", "-c", "unrelated"]);
    assert_eq!(f.get().await.status(), StatusCode::CONFLICT);
    assert_eq!(f.post(&review).await.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn stale_revision_rejects_comment() {
    let f = Fixture::new().await;
    let before = f.app.engine.lock().unwrap().state.clone();
    let original = f.review().await;
    fs::write(f.dir.join("code.rs"), "before\ndifferent\nafter\n").unwrap();
    assert_eq!(f.post(&original).await.status(), StatusCode::CONFLICT);
    let current = f.review().await;
    fs::write(f.dir.join("untracked"), "new").unwrap();
    assert_eq!(f.post(&current).await.status(), StatusCode::CONFLICT);
    let current = f.review().await;
    for (field, value) in [
        ("path", json!("../code.rs")),
        ("path", json!("untracked")),
        ("new_line", json!(1)),
        ("new_line", json!(50)),
        ("assignment_id", json!("unrelated")),
    ] {
        let mut invalid = current.clone();
        invalid[field] = value;
        assert_eq!(f.post(&invalid).await.status(), StatusCode::CONFLICT);
    }
    for (field, value) in [
        ("request_id", json!("")),
        ("comment", json!("   ")),
        ("new_line", json!(0)),
    ] {
        let mut invalid = current.clone();
        invalid[field] = value;
        assert_eq!(f.post(&invalid).await.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(f.app.engine.lock().unwrap().state, before);
    assert_eq!(f.app.store.load_engine_state().unwrap().unwrap(), before);
}

#[tokio::test]
async fn duplicate_rework_is_idempotent() {
    let f = Fixture::new().await;
    f.app
        .engine
        .lock()
        .unwrap()
        .record_worker_report(&f.id, ReportStatus::Ready, "done", None, None, None, NOW)
        .unwrap();
    let mut review = f.review().await;
    let (first, second) = tokio::join!(f.post(&review), f.post(&review));
    assert!(first.status().is_success() && second.status().is_success());
    assert_eq!(
        first.json::<Value>().await.unwrap(),
        second.json::<Value>().await.unwrap()
    );

    let persisted = f.app.store.load_engine_state().unwrap().unwrap();
    let ticket = &persisted.tickets[&f.id];
    assert!(ticket.is_open());
    assert_eq!(ticket.inputs.len(), 2);
    let input = ticket.inputs.last().unwrap();
    assert!(input.from_person && !input.read_by_worker);
    let TicketInputKind::RouterNote { text } = &input.kind else {
        panic!("missing review")
    };
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap()["review"],
        review
    );
    assert_eq!(ticket.assignments.len(), 2);
    assert_eq!(
        ticket.assignments[0].worktree_dir,
        ticket.assignments[1].worktree_dir
    );
    assert_eq!(ticket.assignments[1].status, AssignmentStatus::Pending);
    assert!(
        matches!(persisted.effects.as_slice(), [effect] if matches!(&effect.kind,
        EffectKind::LaunchAssignment { assignment_id, .. } if assignment_id == &ticket.assignments[1].id))
    );

    *f.app.engine.lock().unwrap() = Engine::from_state(persisted.clone());
    assert!(f.post(&review).await.status().is_success());
    review["comment"] = json!("different request");
    assert_eq!(f.post(&review).await.status(), StatusCode::CONFLICT);
    assert_eq!(f.app.engine.lock().unwrap().state, persisted);
}

#[tokio::test]
async fn running_issue_preserves_review_input() {
    let f = Fixture::new().await;
    let consumed = {
        let mut engine = f.app.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.id).unwrap();
        ticket.latest_assignment_mut().unwrap().status = AssignmentStatus::Running;
        ticket.inputs.iter().map(|i| i.id.clone()).collect()
    };
    assert!(f.post(&f.review().await).await.status().is_success());
    let mut engine = Engine::from_state(f.app.store.load_engine_state().unwrap().unwrap());
    assert!(engine.state.effects.is_empty());
    assert_eq!(engine.state.tickets[&f.id].assignments.len(), 1);
    engine
        .record_worker_report_for_inputs(
            &f.id,
            ReportStatus::Ready,
            "done",
            None,
            None,
            None,
            Some(&consumed),
            NOW,
        )
        .unwrap();
    let next = engine.resume_issue_for_unread_inputs(&f.id, NOW).unwrap();
    let ticket = &engine.state.tickets[&f.id];
    assert_eq!(ticket.latest_assignment().unwrap().id, next);
    assert!(ticket.inputs[0].read_by_worker && !ticket.inputs[1].read_by_worker);
    let prompt = build_worker_prompt(ticket, ticket.latest_assignment().unwrap());
    assert!(prompt.contains("Handle empty widgets") && prompt.contains("code.rs"));
}

#[tokio::test]
async fn truncated_diff_is_bounded_and_read_only() {
    let f = Fixture::new().await;
    let long = "界".repeat(50_000);
    fs::write(
        f.dir.join("code.rs"),
        format!("before\ncommitted\n{long}A\n"),
    )
    .unwrap();
    let diff = f.diff().await;
    assert!(diff.truncated);
    assert!(serde_json::to_vec(&diff).unwrap().len() < 128 * 1024);
    assert_eq!(
        f.post(&f.review().await).await.status(),
        StatusCode::CONFLICT
    );
    fs::write(
        f.dir.join("code.rs"),
        format!("before\ncommitted\n{long}B\n"),
    )
    .unwrap();
    assert_ne!(f.diff().await.revision, diff.revision);
}

#[tokio::test]
async fn cannot_rework_interrupted_stopped_or_non_issue_tickets() {
    let f = Fixture::new().await;
    let review = f.review().await;
    {
        let mut engine = f.app.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.id).unwrap();
        ticket.latest_assignment_mut().unwrap().status = AssignmentStatus::Running;
        assert!(engine.recover_interrupted_issue_assignments(NOW));
    }
    assert_eq!(f.post(&review).await.status(), StatusCode::CONFLICT);
    {
        let mut engine = f.app.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.id).unwrap();
        ticket
            .latest_assignment_mut()
            .unwrap()
            .interrupted_by_restart = false;
        engine.stop_ticket(&f.id, "stop", NOW).unwrap();
    }
    assert_eq!(f.post(&review).await.status(), StatusCode::CONFLICT);
    {
        let mut engine = f.app.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.id).unwrap();
        ticket.ended = None;
        ticket.origin_thread_key = "web:general:1".to_owned();
    }
    assert!(f.get().await.status().is_success());
    assert_eq!(f.post(&review).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        f.app.engine.lock().unwrap().state.tickets[&f.id]
            .inputs
            .len(),
        1
    );
}

#[tokio::test]
async fn failed_review_save_does_not_publish_input_or_launch() {
    let f = Fixture::new().await;
    let review = f.review().await;
    let before = f.app.engine.lock().unwrap().state.clone();
    rusqlite::Connection::open(f.root.join("review.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_write BEFORE UPDATE ON engine_state
            BEGIN SELECT RAISE(ABORT, 'test'); END;",
        )
        .unwrap();
    assert_eq!(
        f.post(&review).await.status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(f.app.engine.lock().unwrap().state, before);
    assert_eq!(f.app.store.load_engine_state().unwrap().unwrap(), before);
}
