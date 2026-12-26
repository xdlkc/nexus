//! Run the real issue worker, deferred HTTP report, PR verification, independent
//! review, SQLite and outbox with local Git objects and a deterministic gh stub.
use axum::body::{Body, to_bytes};
use axum::http::Request;
use nexus::config::{NexusConfig, ReviewerConfig};
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ChannelAddress, OutboxPurpose, SourceKindId, TaskKind,
    ThinkEffort, Ticket, Trigger,
};
use nexus::core::signals::SpecBrief;
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{
    LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmRole, LlmToolCall,
};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const NOW: &str = "2026-12-01T12:00:00Z";
const REPO: &str = "example/widget";
pub const URL: &str = "https://github.com/example/widget/pull/8";
pub const TASK: &str = "Handle missing widget names without panicking.";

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

pub fn advance(dir: &Path) -> String {
    let tree = git(dir, &["write-tree"]);
    let head = git(dir, &["commit-tree", &tree, "-p", "HEAD", "-m", "fixture"]);
    git(dir, &["update-ref", "HEAD", &head]);
    head
}

async fn api(app: &SharedAppState, uri: &str, body: Option<Value>) -> Value {
    let mut request = Request::builder().uri(uri);
    let body = match body {
        Some(value) => {
            request = request
                .method("POST")
                .header("content-type", "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = build_http_router(app.clone())
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let data: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1_000_000).await.unwrap()).unwrap();
    assert!(status.is_success(), "{uri}: {status} {data}");
    data
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Approve,
    Block,
    Flag,
    Timeout,
    Invalid,
    Unavailable,
    ToolCall,
    Replace,
    ChangeCommit,
    ChangeRemote,
    AdvanceBoth,
    LateReport,
    Refresh,
    RefreshOtherCommit,
    ReadOnly,
}

pub struct Mock {
    app: SharedAppState,
    pub id: String,
    pub mode: Mode,
    pub packets: Mutex<Vec<Value>>,
    pub criteria: Option<Value>,
}

impl LlmClient for Mock {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        let assignment = self.app.engine.lock().unwrap().state.tickets[&self.id]
            .latest_assignment()
            .unwrap()
            .clone();
        assert_eq!(assignment.status, AssignmentStatus::Running);
        if !request.tools.is_empty() {
            assert_ne!(request.model, "independent");
            let mut report = json!({
                "ticket_id":self.id, "assignment_id":assignment.id,
                "status":"ready", "summary":"Read-only: Already documented."
            });
            if self.mode != Mode::ReadOnly {
                report["summary"] = json!("Verified by worker");
                report["pull_request_url"] = json!("https://github.com/example/widget/pull/999");
            }
            let response = api(&self.app, "/api/worker/report", Some(report)).await;
            assert_eq!(response["pending_verification"], true);
            return Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: vec![LlmToolCall {
                    id: "report".into(),
                    name: "worker_report".into(),
                    // A deferred terminal report takes precedence over the process result.
                    arguments: json!({"status":"blocked","summary":"process result"}),
                }],
            });
        }

        assert_eq!(request.provider, "local");
        assert_eq!(request.model, "independent");
        assert_eq!(request.think_effort, ThinkEffort::High);
        assert_eq!(request.messages.len(), 2);
        assert_eq!(request.messages[0].role, LlmRole::System);
        assert_eq!(request.messages[1].role, LlmRole::User);
        assert!(assignment.pending_report.is_some());
        assert!(
            self.app
                .engine
                .lock()
                .unwrap()
                .state
                .outbox
                .values()
                .all(|message| message.purpose != OutboxPurpose::Result)
        );
        let body = &request.messages[1].content;
        assert!(body.len() <= 128 * 1024);
        assert!(!body.contains("Verified by worker") && !body.contains("pull/999"));
        let packet: Value = serde_json::from_str(body).unwrap();
        let has_spec = !packet["approved_spec"].is_null();
        assert_eq!(packet.get("review_index").is_some(), has_spec);
        assert_eq!(
            request.messages[0].content.contains("evidence_ids"),
            has_spec
        );
        self.packets.lock().unwrap().push(packet.clone());

        let mut tool_calls = vec![];
        let mut decision =
            json!({"verdict":"approve","rationale":"Covered by tests","findings":[]});
        match self.mode {
            Mode::Approve => {}
            Mode::Block => {
                decision = json!({
                    "verdict":"block","rationale":"Regression on empty widgets",
                    "findings":[{"path":"widget.rs","new_line":1,"comment":"Handle empty names"}]
                })
            }
            Mode::Flag => {
                decision = json!({
                    "verdict":"flag","rationale":"Unclear requirement","findings":["Confirm the fallback"]
                })
            }
            Mode::Timeout => return std::future::pending().await,
            Mode::Invalid => decision["head_oid"] = json!("untrusted override"),
            Mode::Unavailable => anyhow::bail!("private provider response"),
            Mode::ToolCall => tool_calls.push(LlmToolCall {
                id: "write".into(),
                name: "worker_report".into(),
                arguments: json!({"status":"ready"}),
            }),
            Mode::Replace => {
                let mut engine = self.app.engine.lock().unwrap();
                let ticket = engine.state.tickets.get_mut(&self.id).unwrap();
                ticket.latest_assignment_mut().unwrap().status = AssignmentStatus::Ended;
                ticket.push_pending_assignment("", NOW);
            }
            Mode::ChangeCommit => {
                advance(Path::new(&assignment.worktree_dir));
            }
            Mode::ChangeRemote | Mode::AdvanceBoth => {
                let root = self.app.config.lock().unwrap().state_dir.clone();
                let head = if self.mode == Mode::AdvanceBoth {
                    advance(Path::new(&assignment.worktree_dir))
                } else {
                    packet["evidence"]["base_oid"].as_str().unwrap().to_owned()
                };
                let update = json!([{"url":URL, "state":"OPEN", "headRefOid":head}]);
                fs::write(root.join("mock-gh.list"), update.to_string()).unwrap();
            }
            Mode::LateReport => {
                let new_report = json!({
                    "ticket_id":self.id, "assignment_id":assignment.id,
                    "status":"blocked", "summary":"I found a regression"
                });
                let response = api(&self.app, "/api/worker/report", Some(new_report)).await;
                assert_eq!(response["pending_verification"], true);
            }
            Mode::Refresh | Mode::RefreshOtherCommit => {
                let mut update = packet["evidence"].clone();
                update["collected_at"] = json!("2099-01-01T00:00:00Z");
                if self.mode == Mode::RefreshOtherCommit {
                    update["head_oid"] = update["base_oid"].clone();
                }
                let key = format!("evidence/{}/{}", self.id, assignment.id);
                self.app.store.set_setting(&key, &update, NOW).unwrap();
            }
            Mode::ReadOnly => panic!("a read-only issue has no PR to review"),
        }
        if let Some(rows) = &self.criteria {
            decision["criteria"] = rows.clone();
        }
        Ok(LlmCompletionResponse {
            content: decision.to_string(),
            tool_calls,
        })
    }
}

pub struct Fixture {
    pub root: PathBuf,
    pub dir: PathBuf,
    pub pr: Value,
    pub runtime: NexusRuntime<HeuristicJevClassifier, Mock>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Fixture {
    pub fn new(mode: Mode) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nexus-review-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let mut config = NexusConfig::default_with_state_dir(root.clone());
        config.reviewer = Some(ReviewerConfig {
            provider: "local".into(),
            model: "independent".into(),
            think_effort: ThinkEffort::High,
            timeout_seconds: if mode == Mode::Timeout { 0 } else { 5 },
        });
        let gh = root.join("mock-gh");
        fs::write(
            &gh,
            r#"#!/bin/sh
set -eu
printf '%s\n' "$1 $2" >> "$0.log"
case "$1 $2" in
  "pr list") cat "$0.list" ;;
  "pr view") [ "$3 $4 $5" = "8 --repo example/widget" ] && cat "$0.view" ;;
  "api repos/example/widget/issues/7/comments") exit 0 ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        config.github.gh_bin = gh;
        let mut engine = Engine::new(config.worktree_root.to_string_lossy());
        engine.receive_trigger(
            Trigger {
                id: "issue".into(),
                source_id: config.github.source_id.clone(),
                source_kind: SourceKindId::Github,
                external_id: "7".into(),
                thread_key: format!("github:issue:{REPO}#7"),
                actor_id: "alice".into(),
                actor_is_bot: false,
                addressed_agent: true,
                text: TASK.into(),
                reply_to_trigger_id: None,
                inline_target: None,
                reply_channel: Some(ChannelAddress::GithubIssueComment {
                    source_id: config.github.source_id.clone(),
                    repo: REPO.into(),
                    number: 7,
                }),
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
        let ticket = engine.state.tickets.get_mut(&id).unwrap();
        ticket.approved_spec = Some(SpecBrief {
            goal: "Preserve widgets".into(),
            acceptance_criteria: vec!["No panic".into()],
            ..Default::default()
        });
        let branch = format!("agent/{}", ticket.short_name);
        let dir = PathBuf::from(&ticket.latest_assignment().unwrap().worktree_dir);
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let base = git(
            &repo,
            &["commit-tree", &git(&repo, &["write-tree"]), "-m", "base"],
        );
        git(&repo, &["update-ref", "HEAD", &base]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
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
        let head = if mode != Mode::ReadOnly {
            fs::write(
                dir.join("widget.rs"),
                "let name = widget.name.unwrap_or_default();\n",
            )
            .unwrap();
            git(&dir, &["add", "widget.rs"]);
            advance(&dir)
        } else {
            base.clone()
        };
        let pr = json!({
            "state":"OPEN","url":URL,"headRefName":branch,"headRefOid":head,
            "baseRefOid":base,"isDraft":false,
            "closingIssuesReferences":[{"number":7,"repository":{"owner":{"login":"example"},"name":"widget"}}],
            "changedFiles":1,"files":[{"path":"widget.rs"}],
            "statusCheckRollup":[{"name":"unit","status":"COMPLETED","conclusion":"SUCCESS"}],
        });
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(engine)),
            store: Arc::new(SqliteStore::open_in_memory().unwrap()),
            config: Arc::new(Mutex::new(config)),
        };
        let runtime = NexusRuntime::new(
            app.engine.clone(),
            app.store.clone(),
            app.config.clone(),
            HeuristicJevClassifier,
            Mock {
                app,
                id,
                mode,
                packets: Mutex::new(vec![]),
                criteria: Some(json!([{
                    "criterion_id":1,"status":"supported",
                    "reason":"Missing names fall back to a default.","evidence_ids":["F1"]
                }])),
            },
        )
        .unwrap();
        let fixture = Self {
            root,
            dir,
            pr,
            runtime,
        };
        fixture.publish();
        fixture
    }

    pub fn publish(&self) {
        fs::write(self.root.join("mock-gh.list"), json!([self.pr]).to_string()).unwrap();
        fs::write(self.root.join("mock-gh.view"), self.pr.to_string()).unwrap();
    }

    pub async fn run(&mut self) -> Ticket {
        let mut summary = RuntimeTickSummary::default();
        self.runtime.drain_effects(&mut summary, NOW).await.unwrap();
        assert_eq!(
            summary.launched_assignments, 1,
            "unexpected automatic continuation"
        );
        let saved = self.runtime.store.load_engine_state().unwrap().unwrap();
        assert_eq!(saved, self.runtime.engine.lock().unwrap().state);
        saved.tickets[&self.runtime.llm.id].clone()
    }

    pub fn messages(&self, purpose: OutboxPurpose) -> Vec<String> {
        self.runtime
            .engine
            .lock()
            .unwrap()
            .state
            .outbox
            .values()
            .filter(|m| m.purpose == purpose)
            .map(|m| m.body.clone())
            .collect()
    }

    pub async fn request(&self, endpoint: &str, body: Option<Value>) -> Value {
        let mock = &self.runtime.llm;
        api(
            &mock.app,
            &format!("/api/tickets/{}/{endpoint}", mock.id),
            body,
        )
        .await
    }
}
