//! The HTTP router, SQLite, assignment worktree and SOP all use the same local PR fixture.

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, ReportStatus, SourceKindId, TaskKind, Ticket, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::sop::{Execution, Executor, Github, GithubExecutor, Input, Node};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

const NOW: &str = "2026-12-01T12:00:00Z";
const REPO: &str = "example/widget";
const PR_URL: &str = "https://github.com/example/widget/pull/8";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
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
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn advance(dir: &Path) -> String {
    let tree = git(dir, &["write-tree"]);
    let oid = git(dir, &["commit-tree", &tree, "-p", "HEAD", "-m", "fixture"]);
    git(dir, &["update-ref", "HEAD", &oid]);
    oid
}

struct Fixture {
    root: PathBuf,
    dir: PathBuf,
    ticket: String,
    assignment: String,
    app: SharedAppState,
    pr: Value,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "nexus-evidence-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let mut config = NexusConfig::default_with_state_dir(root.clone());
        let gh = root.join("mock-gh");
        fs::write(
            &gh,
            r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$0.log"
[ "$1 $2 $3 $4 $5 $6" = "pr view 8 --repo example/widget --json" ]
[ "$GH_PROMPT_DISABLED" = 1 ]
[ "$GH_HOST" = github.com ]
while [ -f "$0.pause" ]; do sleep 0.01; done
cat "$0.json"
"#,
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        config.github.gh_bin = gh;

        let mut engine = Engine::new(config.worktree_root.to_string_lossy());
        engine.receive_trigger(
            Trigger {
                id: "issue".into(),
                source_id: "github".into(),
                source_kind: SourceKindId::Github,
                external_id: "7".into(),
                thread_key: format!("github:issue:{REPO}#7"),
                actor_id: "tester".into(),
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
        let ticket = engine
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
        engine
            .record_worker_report(
                &ticket,
                ReportStatus::Ready,
                "See https://github.com/example/widget/pull/999",
                None,
                Some(format!("github:pr:{REPO}#8")),
                Some(PR_URL.into()),
                NOW,
            )
            .unwrap();
        let t = &engine.state.tickets[&ticket];
        let branch = format!("agent/{}", t.short_name);
        let assignment = t.latest_assignment().unwrap().id.clone();
        let dir = PathBuf::from(&t.latest_assignment().unwrap().worktree_dir);
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let base = git(
            &repo,
            &["commit-tree", &git(&repo, &["write-tree"]), "-m", "base"],
        );
        git(&repo, &["update-ref", "HEAD", &base]);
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
        config.repositories.insert(REPO.into(), repo);
        let head = advance(&dir);
        let pr = json!({
            "state": "OPEN", "url": PR_URL, "isDraft": false, "baseRefName": "main",
            "headRefName": branch, "headRefOid": head, "baseRefOid": base,
            "closingIssuesReferences": [
                {"number":7, "repository":{"owner":{"login":"Example"}, "name":"widget"}}
            ],
            "statusCheckRollup": [{"name":"lint", "status":"COMPLETED", "conclusion":"SUCCESS"}],
            "changedFiles":1, "files":[{"path":"src/lib.rs"}],
        });
        let store = SqliteStore::open(&root.join("state.sqlite")).unwrap();
        store.save_engine_state(&engine.state, NOW).unwrap();
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(engine)),
            config: Arc::new(Mutex::new(config)),
            store: Arc::new(store),
        };
        let fixture = Self {
            root,
            dir,
            ticket,
            assignment,
            app,
            pr,
        };
        fixture.respond(&fixture.pr);
        fixture
    }

    fn respond(&self, pr: &Value) {
        fs::write(self.root.join("mock-gh.json"), pr.to_string()).unwrap();
    }

    fn change(&self, update: impl FnOnce(&mut Ticket)) {
        let mut engine = self.app.engine.lock().unwrap();
        update(engine.state.tickets.get_mut(&self.ticket).unwrap());
    }

    fn saved(&self) -> Option<Value> {
        self.app
            .store
            .get_setting(&format!("evidence/{}/{}", self.ticket, self.assignment))
            .unwrap()
    }

    async fn request(&self, method: &str, expected: StatusCode) -> Value {
        let suffix = if method == "POST" { "/refresh" } else { "" };
        let path = format!("/api/tickets/{}/evidence{suffix}", self.ticket);
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let response = build_http_router(self.app.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        if status.is_success() {
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
        let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(status, expected, "{result}");
        result
    }
}

#[tokio::test]
async fn evidence_requires_owned_issue_pr() {
    let f = Fixture::new();
    assert!(f.request("GET", StatusCode::OK).await["bundle"].is_null());
    f.change(|t| t.follows[0].own = false);
    for method in ["POST", "GET"] {
        f.request(method, StatusCode::CONFLICT).await;
    }
    f.change(|t| {
        t.follows[0].own = true;
        t.follows[0].thread_key = "github:pr:elsewhere/widget#8".into();
    });
    f.request("POST", StatusCode::CONFLICT).await;
    f.change(|t| {
        t.follows[0].thread_key = format!("github:pr:{REPO}#8");
        let mut second = t.follows[0].clone();
        second.thread_key = format!("github:pr:{REPO}#9");
        t.follows.push(second);
    });
    f.request("POST", StatusCode::CONFLICT).await;
    f.change(|t| {
        t.follows.pop();
        t.latest_assignment_mut().unwrap().ticket_id = "foreign".into();
    });
    f.request("POST", StatusCode::CONFLICT).await;
    f.change(|t| {
        t.latest_assignment_mut().unwrap().ticket_id = f.ticket.clone();
        t.origin_thread_key = "chat:7".into();
    });
    f.request("POST", StatusCode::CONFLICT).await;
    assert!(!f.root.join("mock-gh.log").exists());
    assert!(f.saved().is_none());
}

#[tokio::test]
async fn invalid_github_identity_or_linkage_cannot_replace_evidence() {
    let f = Fixture::new();
    let saved = f.request("POST", StatusCode::OK).await;
    for (field, invalid) in [
        ("url", json!("https://github.com/elsewhere/widget/pull/8")),
        ("url", json!("https://github.com/example/widget/pull/9")),
        ("headRefName", json!("agent/another")),
        ("state", json!("CLOSED")),
        ("closingIssuesReferences", json!([])),
        (
            "closingIssuesReferences",
            json!([{"number":7,"repository":{"owner":{"login":"other"},"name":"widget"}}]),
        ),
        (
            "closingIssuesReferences",
            json!([{"number":9,"repository":{"owner":{"login":"example"},"name":"widget"}}]),
        ),
    ] {
        let mut pr = f.pr.clone();
        pr[field] = invalid;
        f.respond(&pr);
        f.request("POST", StatusCode::CONFLICT).await;
    }
    let mut invalid = f.pr.clone();
    invalid["headRefOid"] = json!("not-a-commit");
    f.respond(&invalid);
    f.request("POST", StatusCode::BAD_GATEWAY).await;
    fs::remove_file(f.root.join("mock-gh.json")).unwrap();
    let failure = f.request("POST", StatusCode::BAD_GATEWAY).await;
    assert!(!failure.to_string().contains("mock-gh"));
    assert_eq!(f.request("GET", StatusCode::OK).await, saved);
    f.change(|t| t.follows[0].thread_key = format!("github:pr:{REPO}#9"));
    f.request("GET", StatusCode::CONFLICT).await;
}

#[tokio::test]
async fn missing_checks_are_not_success() {
    let f = Fixture::new();
    let mut pr = f.pr.clone();
    pr["isDraft"] = json!(true);
    for rollup in [json!([]), Value::Null] {
        pr["statusCheckRollup"] = rollup;
        f.respond(&pr);
        let response = f.request("POST", StatusCode::OK).await;
        assert_eq!(response["bundle"]["is_draft"], true);
        assert_eq!(
            response["bundle"]["checks"],
            json!({"outcome":"missing", "items":[]})
        );
    }
}

#[tokio::test]
async fn evidence_rejects_a_different_local_branch_even_at_the_same_commit() {
    let f = Fixture::new();
    let original = f.request("POST", StatusCode::OK).await;
    git(&f.dir, &["switch", "-q", "-c", "unrelated"]);
    assert_eq!(git(&f.dir, &["rev-parse", "HEAD"]), f.pr["headRefOid"]);
    f.request("GET", StatusCode::CONFLICT).await;
    f.request("POST", StatusCode::CONFLICT).await;
    assert_eq!(f.saved().unwrap(), original["bundle"]);
}

#[tokio::test]
async fn head_mismatch_marks_bundle_stale() {
    let f = Fixture::new();
    let initial = f.request("POST", StatusCode::OK).await;
    let bundle = &initial["bundle"];
    assert_eq!(bundle["ticket_id"], f.ticket);
    assert_eq!(bundle["assignment_id"], f.assignment);
    assert_eq!(bundle["pr_url"], PR_URL);
    assert_eq!(bundle["head_oid"], f.pr["headRefOid"]);
    assert_eq!(bundle["base_oid"], f.pr["baseRefOid"]);
    assert_eq!(bundle["checks"]["outcome"], "success");
    assert_eq!(bundle["changed_files"]["incomplete"], false);
    assert_eq!(bundle["risk_reasons"], json!([]));
    assert_eq!(initial["stale"], false);
    assert_eq!(&f.saved().unwrap(), bundle);
    let next = advance(&f.dir);
    let stale = f.request("GET", StatusCode::OK).await;
    assert_eq!(stale["stale"], true);
    assert_eq!(stale["local_head_oid"], next);
    assert_eq!(&stale["bundle"], bundle);
    assert_eq!(&f.saved().unwrap(), bundle);
    let calls = fs::read_to_string(f.root.join("mock-gh.log")).unwrap();
    assert_eq!(calls.lines().count(), 1);
    let (_, fields) = calls.trim().split_once("--json ").unwrap();
    for field in [
        "headRefName",
        "headRefOid",
        "baseRefOid",
        "changedFiles",
        "files",
        "closingIssuesReferences",
        "statusCheckRollup",
        "isDraft",
        "url",
        "state",
    ] {
        assert!(fields.split(',').any(|v| v == field), "missing {field}");
    }

    let refresh = f.request("POST", StatusCode::OK).await;
    assert_eq!(refresh["stale"], true);
    assert_eq!(refresh["bundle"]["head_oid"], bundle["head_oid"]);
    let mut pushed = f.pr.clone();
    pushed["headRefOid"] = json!(next);
    f.respond(&pushed);
    let current = f.request("POST", StatusCode::OK).await;
    assert_eq!(current["stale"], false);
    assert_eq!(f.saved().unwrap()["head_oid"], next);
    f.change(|t| {
        t.push_pending_assignment("", NOW);
    });
    assert!(f.request("GET", StatusCode::OK).await["bundle"].is_null());
    assert_eq!(f.saved().unwrap(), current["bundle"]);
}

#[tokio::test]
async fn protected_paths_raise_review_risk() {
    let f = Fixture::new();
    let mut pr = f.pr.clone();
    pr["files"] = json!([
        {"path":"db/migrations/001.sql"}, {"path":"src/auth/session.rs"},
        {"path":".github/workflows/build.yml"}, {"path":"tests/fixtures/a"},
        {"path":"tests/fixtures/b"}, {"path":"src/author.rs"}
    ]);
    pr["changedFiles"] = json!(108);
    pr["statusCheckRollup"] = json!([
        {"name":"build", "workflowName":"CI", "status":"COMPLETED", "conclusion":"NEUTRAL"},
        {"context":"linter", "state":"PENDING"},
        {"name":"unit", "status":"COMPLETED", "conclusion":"FAILURE"},
    ]);
    f.respond(&pr);
    let response = f.request("POST", StatusCode::OK).await;
    let bundle = &response["bundle"];
    assert_eq!(bundle["changed_files"]["incomplete"], true);
    assert_eq!(bundle["changed_files"]["total"], 108);
    assert_eq!(
        bundle["changed_files"]["paths"].as_array().unwrap().len(),
        6
    );
    assert_eq!(
        bundle["risk_reasons"],
        json!([
            {"kind":"ci_workflow", "path":".github/workflows/build.yml"},
            {"kind":"migration", "path":"db/migrations/001.sql"},
            {"kind":"authentication", "path":"src/auth/session.rs"},
            {"kind":"test_infrastructure", "path":"tests/fixtures/a"}
        ])
    );
    assert_eq!(
        bundle["checks"],
        json!({
            "outcome":"failed", "items":[
                {"name":"CI / build", "outcome":"success", "detail":"NEUTRAL"},
                {"name":"linter", "outcome":"pending", "detail":"PENDING"},
                {"name":"unit", "outcome":"failed", "detail":"FAILURE"}
            ]
        })
    );

    pr["changedFiles"] = Value::Null;
    pr["files"] = json!([{"path":"src/author.rs"}]);
    f.respond(&pr);
    let unknown = f.request("POST", StatusCode::OK).await;
    assert_eq!(unknown["bundle"]["changed_files"]["incomplete"], true);
    assert_eq!(unknown["bundle"]["risk_reasons"], json!([]));
    pr["changedFiles"] = json!(1);
    pr["files"] = Value::Null;
    f.respond(&pr);
    let unavailable = f.request("POST", StatusCode::OK).await;
    assert_eq!(
        unavailable["bundle"]["changed_files"],
        json!({
            "total":1, "paths":[], "incomplete":true
        })
    );
}

#[tokio::test]
async fn existing_sop_check_semantics_are_preserved() {
    let f = Fixture::new();
    let mut executor = GithubExecutor::new(
        Github::new(f.root.join("mock-gh"), REPO.into()).unwrap(),
        Input {
            issue: Some(7),
            pr: Some(8),
            tag: None,
        },
        String::new(),
        f.root.join("audit"),
    );
    let mut pr = f.pr.clone();
    pr["statusCheckRollup"] = json!([
        {"status":"COMPLETED","conclusion":"SUCCESS"},
        {"status":"COMPLETED","conclusion":"SKIPPED"},
        {"status":"COMPLETED","conclusion":"NEUTRAL"},
        {"state":"SUCCESS"}
    ]);
    f.respond(&pr);
    assert!(matches!(
        executor.execute(Node::VerifyPr).await.unwrap(),
        Execution::Completed(_)
    ));
    for pending in [
        json!({"status":"IN_PROGRESS"}),
        json!({"state":"EXPECTED"}),
        json!({}),
    ] {
        pr["statusCheckRollup"] = json!([pending, {"state":"SUCCESS"}]);
        f.respond(&pr);
        assert!(matches!(
            executor.execute(Node::VerifyPr).await.unwrap(),
            Execution::Waiting(_)
        ));
    }
    for failed in [
        json!({"status":"COMPLETED", "conclusion":"CANCELLED"}),
        json!({"status":"COMPLETED"}),
        json!({"state":"FAILURE"}),
        json!({"state":"ERROR"}),
    ] {
        pr["statusCheckRollup"] = json!([{"status":"QUEUED"}, failed]);
        f.respond(&pr);
        assert!(
            executor
                .execute(Node::VerifyPr)
                .await
                .unwrap_err()
                .to_string()
                .contains("check failed")
        );
    }
    pr["statusCheckRollup"] = json!([]);
    f.respond(&pr);
    assert!(
        executor
            .execute(Node::VerifyPr)
            .await
            .unwrap_err()
            .to_string()
            .contains("no checks")
    );
    pr["isDraft"] = json!(true);
    f.respond(&pr);
    assert!(matches!(
        executor.execute(Node::VerifyPr).await.unwrap(),
        Execution::Waiting(_)
    ));
}

#[tokio::test]
async fn refresh_rechecks_ownership_after_github_returns() {
    let f = Fixture::new();
    let pause = f.root.join("mock-gh.pause");
    fs::write(&pause, "").unwrap();
    let replace = async {
        while !f.root.join("mock-gh.log").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        f.change(|t| {
            t.push_pending_assignment("", NOW);
        });
        fs::remove_file(pause).unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(f.request("POST", StatusCode::CONFLICT), replace);
    })
    .await
    .unwrap();
    assert!(f.saved().is_none());
    assert!(f.request("GET", StatusCode::OK).await["bundle"].is_null());
}
