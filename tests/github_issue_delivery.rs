use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentReport, AssignmentStatus, ChannelAddress, ExecutionTarget,
    HarnessKind, ReportStatus, SourceKindId, ThinkEffort, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

const NOW: &str = "2026-11-18T04:00:00Z";

#[test]
fn an_unsupported_issue_worker_automatically_resumes_on_configured_target_once() {
    use nexus::core::model::AcceptMode;
    let mut cfg = NexusConfig::default_with_state_dir("/tmp/nexus-model-recovery".into());
    cfg.github.repos.push("acme/widget".to_owned());
    let (mut engine, ticket_id) = accept_issue(&cfg);
    engine.state.accept_mode = Some(AcceptMode::Auto);
    let preferred = ExecutionTarget {
        harness: HarnessKind::Codex,
        provider: "openai".to_owned(),
        model: "available".to_owned(),
        think_effort: ThinkEffort::High,
    };
    let fail = |engine: &mut Engine| engine.record_worker_report(
        &ticket_id, ReportStatus::Blocked, "API Error: 400 UNKNOWN_MODEL",
        None, None, None, NOW,
    ).unwrap();
    fail(&mut engine);
    engine.state.effects.clear();
    assert!(engine.recover_github_issue_model_failures(&cfg.github.repos, &preferred, NOW));
    let ticket = &engine.state.tickets[&ticket_id];
    assert_eq!(ticket.assignments.len(), 2);
    assert_eq!(ticket.current_target(), preferred);
    assert_eq!(ticket.assignments[0].worktree_dir, ticket.assignments[1].worktree_dir);
    fail(&mut engine);
    assert!(!engine.recover_github_issue_model_failures(&cfg.github.repos, &preferred, NOW));
}

#[test]
fn restart_block_survives_model_error_in_last_report() {
    use nexus::core::model::{AcceptMode, EffectKind, TaskKind};

    let mut cfg = NexusConfig::default_with_state_dir(std::env::temp_dir().join("nexus-restart"));
    cfg.github.repos.push("acme/widget".to_owned());
    let issue_rule = cfg
        .proactive_rules
        .iter_mut()
        .find(|rule| rule.id == "bug_repro_fix")
        .unwrap();
    issue_rule.default_target = Some(TaskKind::HardDebug.default_target());
    let fallback = cfg.github_issue_worker().unwrap();

    for status in [ReportStatus::Blocked, ReportStatus::Progress] {
        let (mut engine, ticket_id) = accept_issue(&cfg);
        engine.state.accept_mode = Some(AcceptMode::Auto);
        engine.state.effects.clear();
        let current = engine
            .state
            .tickets
            .get_mut(&ticket_id)
            .unwrap()
            .latest_assignment_mut()
            .unwrap();
        assert_ne!(&current.target, fallback);
        let worktree = current.worktree_dir.clone();
        current.status = AssignmentStatus::Running;
        let summary = "API Error: 400 UNKNOWN_MODEL while checking the login fix";
        let report = AssignmentReport {
            status,
            summary: summary.to_owned(),
            question: None,
            pull_request_url: None,
            at: NOW.to_owned(),
        };
        if status == ReportStatus::Progress {
            current.latest_report = Some(report);
        } else {
            current.pending_report = Some(report);
        }

        assert!(engine.recover_interrupted_issue_assignments(NOW));
        let store = SqliteStore::open_in_memory().unwrap();
        store.save_engine_state(&engine.state, NOW).unwrap();
        let mut engine = Engine::from_state(store.load_engine_state().unwrap().unwrap());
        for _ in 0..2 {
            assert!(
                !engine.recover_github_issue_model_failures(&cfg.github.repos, fallback, NOW),
                "unverified {status:?} report triggered a fallback"
            );
        }
        let ticket = &engine.state.tickets[&ticket_id];
        assert!(ticket.is_open());
        assert_eq!(ticket.assignments.len(), 1);
        let blocked = &ticket.assignments[0];
        assert_eq!(blocked.status, AssignmentStatus::Ended);
        assert!(blocked.interrupted_by_restart);
        assert!(blocked.pending_report.is_none());
        let report = blocked.latest_report.as_ref().unwrap();
        assert_eq!(report.status, ReportStatus::Blocked);
        assert!(report.summary.contains(summary));
        assert!(engine.state.effects.is_empty());

        let mut reply = engine.state.triggers["issue-8"].clone();
        reply.id = "resume".to_owned();
        reply.external_id = "comment-9".to_owned();
        reply.text = "The previous worker has stopped. Please resume.".to_owned();
        reply.at = "2026-11-18T04:01:00Z".to_owned();
        engine.receive_trigger(reply, AdmissionStrength::Explicit);
        let ticket = &engine.state.tickets[&ticket_id];
        assert_eq!(ticket.assignments.len(), 2);
        let resumed = &ticket.assignments[1];
        assert_eq!(resumed.status, AssignmentStatus::Pending);
        assert!(!resumed.interrupted_by_restart);
        assert_eq!(resumed.worktree_dir, worktree);
        assert_eq!(resumed.target, ticket.assignments[0].target);
        assert_eq!(engine.state.effects.len(), 1);
        assert_eq!(
            engine.state.effects[0].kind,
            EffectKind::LaunchAssignment {
                ticket_id,
                assignment_id: resumed.id.clone(),
            }
        );
    }
}

#[test]
fn restart_block_cannot_be_cleared_by_old_inputs_or_a_bot_reply() {
    let cfg = NexusConfig::default_with_state_dir(std::env::temp_dir().join("nexus-restart"));
    let (mut engine, ticket_id) = accept_issue(&cfg);
    engine
        .record_worker_report(
            &ticket_id,
            ReportStatus::Progress,
            "Checking the login fix",
            None,
            None,
            None,
            NOW,
        )
        .unwrap();
    assert!(engine.recover_interrupted_issue_assignments(NOW));
    assert!(
        engine
            .resume_issue_for_unread_inputs(&ticket_id, NOW)
            .is_none()
    );

    let mut bot = engine.state.triggers["issue-8"].clone();
    bot.id = "ci-result".to_owned();
    bot.external_id = "comment-10".to_owned();
    bot.actor_id = "github-actions[bot]".to_owned();
    bot.actor_is_bot = true;
    bot.text = "CI passed".to_owned();
    engine.receive_trigger(bot, AdmissionStrength::Inferred);
    assert_eq!(engine.state.tickets[&ticket_id].assignments.len(), 1);
}

#[tokio::test]
async fn watched_issue_eval_recovers_after_losing_its_effect_and_retries_with_backoff() {
    use nexus::core::model::AcceptMode;
    use nexus::router::jev::{ClassifierContext, ClassifierResult, JevClassifier};

    struct UncertainJev;
    impl JevClassifier for UncertainJev {
        async fn classify(&self, _: &ClassifierContext) -> anyhow::Result<ClassifierResult> {
            Ok(ClassifierResult { model: "test".to_owned(), answers: BTreeMap::new() })
        }
    }
    struct UnavailableRouter(AtomicUsize);
    impl LlmClient for UnavailableRouter {
        async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
            if self.0.fetch_add(1, Ordering::Relaxed) < 6 {
                anyhow::bail!("router temporarily unavailable");
            }
            Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: vec![LlmToolCall {
                    id: "test-route".to_owned(),
                    name: "orchestrator_route".to_owned(),
                    arguments: serde_json::json!({"action":"ignore","reason":"test issue evaluated"}),
                }],
            })
        }
    }
    let scratch = std::env::temp_dir().join(format!("nexus-eval-recovery-{}", std::process::id()));
    let mut cfg = NexusConfig::default_with_state_dir(scratch.clone());
    cfg.github.repos.push("acme/widget".to_owned());
    let trigger = accept_issue(&cfg).0.state.triggers["issue-8"].clone();
    let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
    engine.state.accept_mode = Some(AcceptMode::Auto);
    engine.receive_trigger(trigger, AdmissionStrength::Explicit);
    engine.state.effects.clear();
    let store = Arc::new(SqliteStore::open_in_memory().unwrap());
    let engine = Arc::new(Mutex::new(engine));
    let mut runtime = NexusRuntime::new(
        Arc::clone(&engine), Arc::clone(&store), Arc::new(Mutex::new(cfg)),
        UncertainJev, UnavailableRouter(AtomicUsize::new(0)),
    ).unwrap();
    let mut summary = RuntimeTickSummary::default();
    runtime.drain_effects(&mut summary, NOW).await.unwrap();
    assert_eq!(runtime.llm.0.load(Ordering::Relaxed), 1);
    runtime.drain_effects(&mut summary, NOW).await.unwrap();
    assert_eq!(runtime.llm.0.load(Ordering::Relaxed), 1);
    for retry in 1..=5 {
        let now = format!("2026-11-18T04:{:02}:00Z", retry * 6);
        runtime.drain_effects(&mut summary, &now).await.unwrap();
    }
    let persisted = store.load_engine_state().unwrap().unwrap();
    assert_eq!(persisted.effects.len(), 1);
    assert_eq!(persisted.effects[0].attempts, 6);
    runtime.drain_effects(&mut summary, "2026-11-18T04:36:00Z").await.unwrap();
    let persisted = store.load_engine_state().unwrap().unwrap();
    assert!(persisted.effects.is_empty());
    assert!(persisted.threads["github:issue:acme/widget#8"].queued_trigger_ids.is_empty());
    assert_eq!(summary.evaluated_batches, 1);
    std::fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn an_interrupted_issue_can_resume_from_a_follow_up_after_restart() {
    let cfg = NexusConfig::default_with_state_dir(
        std::env::temp_dir().join(format!("nexus-recover-issue-{}", std::process::id())),
    );
    let (mut engine, ticket_id) = accept_issue(&cfg);
    engine.state.effects.clear();
    let current = engine
        .state
        .tickets
        .get_mut(&ticket_id)
        .unwrap()
        .latest_assignment_mut()
        .unwrap();
    current.status = AssignmentStatus::Running;
    current.pending_report = Some(AssignmentReport {
        status: ReportStatus::Ready,
        summary: "Unverified result".to_owned(),
        question: None,
        pull_request_url: Some("https://github.com/acme/widget/pull/999".to_owned()),
        at: NOW.to_owned(),
    });
    let worktree = current.worktree_dir.clone();
    let mut pre_crash_follow_up = engine.state.triggers["issue-8"].clone();
    pre_crash_follow_up.id = "pre-crash-follow-up".to_owned();
    pre_crash_follow_up.external_id = "pre-crash-follow-up".to_owned();
    pre_crash_follow_up.text = "Follow-up sent right before daemon crash".to_owned();
    engine.receive_trigger(pre_crash_follow_up, AdmissionStrength::Explicit);
    assert!(!engine.state.effects.is_empty());

    let store = Arc::new(SqliteStore::open(Path::new(":memory:")).unwrap());
    store.save_engine_state(&engine.state, NOW).unwrap();
    let engine = Arc::new(Mutex::new(Engine::from_state(
        store.load_engine_state().unwrap().unwrap(),
    )));
    let _runtime = NexusRuntime::new(
        Arc::clone(&engine),
        Arc::clone(&store),
        Arc::new(Mutex::new(cfg.clone())),
        HeuristicJevClassifier,
        IssueWorker {
            mode: "publish",
            launches: Mutex::new(Vec::new()),
        },
    )
    .unwrap();
    let mut engine = engine.lock().unwrap();
    let persisted = store.load_engine_state().unwrap().unwrap();
    assert!(
        persisted.effects.is_empty(),
        "pre-crash DeliverInputs must not auto-launch into an interrupted worktree"
    );
    let ticket = &persisted.tickets[&ticket_id];
    let recovered = ticket.latest_assignment().unwrap();
    assert!(ticket.is_open());
    assert!(ticket.follows.is_empty());
    assert_eq!(recovered.status, AssignmentStatus::Ended);
    assert_eq!(
        recovered.latest_report.as_ref().unwrap().status,
        ReportStatus::Blocked
    );
    assert!(recovered.pending_report.is_none());
    assert!(ticket.inputs.iter().all(|inp| !inp.read_by_worker));

    let mut follow_up = engine.state.triggers["issue-8"].clone();
    follow_up.id = "follow-up".to_owned();
    follow_up.external_id = "follow-up".to_owned();
    follow_up.thread_key = "github:issue:acme/widget#19".to_owned();
    engine.receive_trigger(follow_up, AdmissionStrength::Explicit);
    engine
        .attach_trigger_to_ticket("follow-up", &ticket_id, NOW)
        .unwrap();
    let resumed = engine.state.tickets[&ticket_id]
        .latest_assignment()
        .unwrap();
    assert_eq!(resumed.status, AssignmentStatus::Pending);
    assert_eq!(resumed.worktree_dir, worktree);
}

struct IssueWorker {
    mode: &'static str,
    launches: Mutex<Vec<String>>,
}

#[tokio::test]
async fn sop_issue_start_acknowledges_once_and_lookup_never_dispatches() {
    let scratch = std::env::temp_dir().join(format!("nexus-sop-dispatch-{}", std::process::id()));
    let checkout = scratch.join("repo");
    std::fs::create_dir_all(checkout.join(".git")).unwrap();
    let mut cfg = NexusConfig::default_with_state_dir(scratch.clone());
    cfg.repositories.insert("acme/widget".to_owned(), checkout);
    let trigger = accept_issue(&cfg).0.state.triggers["issue-8"].clone();
    let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
    engine.receive_trigger(trigger, AdmissionStrength::Explicit);
    let state = SharedAppState {
        engine: Arc::new(Mutex::new(engine)),
        store: Arc::new(SqliteStore::open(Path::new(":memory:")).unwrap()),
        config: Arc::new(Mutex::new(cfg)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/api/sop/issues", listener.local_addr().unwrap());
    let router = build_http_router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::new();
    for (start, status) in [
        (false, reqwest::StatusCode::NOT_FOUND),
        (true, reqwest::StatusCode::ACCEPTED),
        (true, reqwest::StatusCode::OK),
    ] {
        let response = client.post(&endpoint)
            .json(&serde_json::json!({"repo":"acme/widget","number":8,"start":start}))
            .send().await.unwrap();
        assert_eq!(response.status(), status);
    }
    {
        let engine = state.engine.lock().unwrap();
        assert_eq!(engine.state.tickets.len(), 1);
        assert_eq!(engine.state.outbox.values().filter(|message|
            message.purpose == nexus::core::model::OutboxPurpose::Acknowledgement).count(), 1);
        assert!(!engine.state.effects.iter().any(|effect|
            matches!(effect.kind, nexus::core::model::EffectKind::RunEval { .. })));
    }
    server.abort();
    std::fs::remove_dir_all(scratch).unwrap();
}

impl LlmClient for IssueWorker {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        let mut launches = self.launches.lock().unwrap();
        let tool = if request.messages.len() == 2 {
            launches.push(request.messages[1].content.clone());
            let command = if self.mode == "read_only" {
                "git status --short"
            } else if launches.len() > 1 && self.mode != "unpublished" {
                "git add fix.txt && git -c user.name=Nexus -c user.email=nexus@example.com commit -qm fix"
            } else {
                "printf 'fix\n' > fix.txt"
            };
            ("run_command", serde_json::json!({ "command": command }))
        } else if self.mode == "read_only" {
            (
                "worker_report",
                serde_json::json!({
                    "status": "ready", "summary": "Read-only: The login setting is documented."
                }),
            )
        } else if self.mode == "question" {
            (
                "worker_report",
                serde_json::json!({
                    "status": "waiting", "summary": "Need the failing fixture",
                    "question": "Could you upload the failing fixture?"
                }),
            )
        } else if self.mode == "unpublished" {
            (
                "worker_report",
                serde_json::json!({
                    "status": "blocked", "summary": "Implementation is not finished",
                    "question": "Should I keep going?"
                }),
            )
        } else {
            (
                "worker_report",
                serde_json::json!({
                    "status": "ready", "summary": "The fix is complete",
                    "pull_request_url": "https://github.com/acme/widget/pull/999"
                }),
            )
        };
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "test-tool".to_owned(),
                name: tool.0.to_owned(),
                arguments: tool.1,
            }],
        })
    }
}

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn accept_issue(cfg: &NexusConfig) -> (Engine, String) {
    let mut engine = Engine::new(cfg.worktree_root.to_string_lossy());
    engine.receive_trigger(
        Trigger {
            id: "issue-8".to_owned(),
            source_id: cfg.github.source_id.clone(),
            source_kind: SourceKindId::Github,
            external_id: "8".to_owned(),
            thread_key: "github:issue:acme/widget#8".to_owned(),
            actor_id: "alice".to_owned(),
            actor_is_bot: false,
            addressed_agent: true,
            text: "Fix the login crash".to_owned(),
            reply_to_trigger_id: None,
            inline_target: None,
            reply_channel: Some(ChannelAddress::GithubIssueComment {
                source_id: cfg.github.source_id.clone(),
                repo: "acme/widget".to_owned(),
                number: 8,
            }),
            at: NOW.to_owned(),
            meta: BTreeMap::new(),
        },
        AdmissionStrength::Explicit,
    );
    let ticket_id = engine
        .accept_ticket(
            "issue-8",
            "Fix the login crash",
            Some("acme/widget".to_owned()),
            AdmissionStrength::Explicit,
            vec![],
            ExecutionTarget {
                harness: HarnessKind::PiNative,
                provider: "test".to_owned(),
                model: "test".to_owned(),
                think_effort: ThinkEffort::Medium,
            },
            None,
            NOW,
        )
        .unwrap();
    (engine, ticket_id)
}

fn setup_issue_repo_and_mock_gh(
    scratch: &Path,
    has_origin_main: bool,
    stale_pr: bool,
) -> NexusConfig {
    let _ = std::fs::remove_dir_all(scratch);
    let checkout = scratch.join("repo");
    std::fs::create_dir_all(&checkout).unwrap();
    git(&checkout, &["init", "-q", "-b", "main"]);
    git(
        &checkout,
        &[
            "-c",
            "user.name=Nexus",
            "-c",
            "user.email=nexus@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "base",
        ],
    );
    if has_origin_main {
        git(
            &checkout,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
    }

    let mut cfg = NexusConfig::default_with_state_dir(scratch.to_path_buf());
    cfg.repositories.insert("acme/widget".to_owned(), checkout);
    cfg.github.gh_bin = scratch.join("mock-gh");
    let oid = if stale_pr {
        "old-commit"
    } else {
        "$(git rev-parse HEAD)"
    };
    std::fs::write(
        &cfg.github.gh_bin,
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"pr list\" ]; then\n  printf '[{{\"url\":\"https://github.com/acme/widget/pull/12\",\"state\":\"OPEN\",\"headRefOid\":\"%s\"}}]\\n' \"{oid}\"\nfi\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&cfg.github.gh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    cfg
}

struct ConcurrentFollowUpWorker {
    first_turn_mode: &'static str,
    api_base: String,
    ticket_id: String,
    source_id: String,
    launches: Mutex<Vec<String>>,
}

impl LlmClient for ConcurrentFollowUpWorker {
    async fn complete(
        &self,
        request: &LlmCompletionRequest,
    ) -> anyhow::Result<LlmCompletionResponse> {
        let launch_num = {
            let mut launches = self.launches.lock().unwrap();
            if request.messages.len() == 2 {
                launches.push(request.messages[1].content.clone());
            }
            launches.len()
        };

        if request.messages.len() == 2 && launch_num == 1 {
            let client = reqwest::Client::new();
            for (idx, text) in [
                (1, "Also document the logout redirect"),
                (2, "And verify empty token handling"),
            ] {
                let resp = client
                    .post(format!("{}/api/triggers", self.api_base))
                    .json(&Trigger {
                        id: format!("follow-{idx}"),
                        source_id: self.source_id.clone(),
                        source_kind: SourceKindId::Github,
                        external_id: format!("comment-{idx}"),
                        thread_key: "github:issue:acme/widget#8".to_owned(),
                        actor_id: "alice".to_owned(),
                        actor_is_bot: false,
                        addressed_agent: idx == 1,
                        text: text.to_owned(),
                        reply_to_trigger_id: None,
                        inline_target: None,
                        reply_channel: Some(ChannelAddress::GithubIssueComment {
                            source_id: self.source_id.clone(),
                            repo: "acme/widget".to_owned(),
                            number: 8,
                        }),
                        at: "2026-11-18T04:01:00Z".to_owned(),
                        meta: BTreeMap::new(),
                    })
                    .send()
                    .await?;
                assert_eq!(resp.status(), reqwest::StatusCode::OK);
            }
            let asg_id = format!("asg-{}-1", self.ticket_id);
            let prog_resp = client
                .post(format!("{}/api/worker/report", self.api_base))
                .json(&serde_json::json!({
                    "ticket_id": self.ticket_id,
                    "assignment_id": asg_id,
                    "status": "progress",
                    "summary": "Inspecting login handler"
                }))
                .send()
                .await?;
            assert_eq!(prog_resp.status(), reqwest::StatusCode::OK);

            let command = if self.first_turn_mode == "publish" {
                "printf 'v1\n' > fix.txt && git add fix.txt && git -c user.name=Nexus -c user.email=nexus@example.com commit -qm 'initial fix'"
            } else {
                "git status --short"
            };
            return Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: vec![LlmToolCall {
                    id: "cmd-1".to_owned(),
                    name: "run_command".to_owned(),
                    arguments: serde_json::json!({ "command": command }),
                }],
            });
        }

        if request.messages.len() == 2 && launch_num == 2 {
            return Ok(LlmCompletionResponse {
                content: String::new(),
                tool_calls: vec![LlmToolCall {
                    id: "cmd-2".to_owned(),
                    name: "run_command".to_owned(),
                    arguments: serde_json::json!({
                        "command": "printf 'v2\n' > fix.txt && git add fix.txt && git -c user.name=Nexus -c user.email=nexus@example.com commit -qm 'apply follow-ups'"
                    }),
                }],
            });
        }

        let report_args = if launch_num == 1 && self.first_turn_mode == "read_only" {
            serde_json::json!({
                "status": "ready",
                "summary": "Read-only: Login crash root cause documented."
            })
        } else {
            serde_json::json!({
                "status": "ready",
                "summary": "Published PR with requested changes",
                "pull_request_url": "https://github.com/acme/widget/pull/12"
            })
        };

        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "rep".to_owned(),
                name: "worker_report".to_owned(),
                arguments: report_args,
            }],
        })
    }
}

#[tokio::test]
async fn github_issue_continues_unpublished_work_and_reports_only_the_verified_pr() {
    for mode in [
        "publish",
        "no_base",
        "unpublished",
        "stale_pr",
        "question",
        "read_only",
    ] {
        let scratch =
            std::env::temp_dir().join(format!("nexus-issue-{}-{mode}", std::process::id()));
        let cfg = setup_issue_repo_and_mock_gh(&scratch, mode != "no_base", mode == "stale_pr");
        let store = Arc::new(SqliteStore::open(&scratch.join("nexus.db")).unwrap());
        let (engine, ticket_id) = accept_issue(&cfg);
        let engine = Arc::new(Mutex::new(engine));
        let mut runtime = NexusRuntime::new(
            Arc::clone(&engine),
            store,
            Arc::new(Mutex::new(cfg)),
            HeuristicJevClassifier,
            IssueWorker {
                mode,
                launches: Mutex::new(Vec::new()),
            },
        )
        .unwrap();
        runtime
            .drain_effects(&mut RuntimeTickSummary::default(), NOW)
            .await
            .unwrap();
        {
            let engine = engine.lock().unwrap();
            let ticket = &engine.state.tickets[&ticket_id];
            let launches = runtime.llm.launches.lock().unwrap();
            let report = ticket
                .latest_assignment()
                .unwrap()
                .latest_report
                .as_ref()
                .unwrap();
            let lessons = nexus::workers::lessons::list(&runtime.store, "acme/widget").unwrap();
            if matches!(mode, "publish" | "no_base") {
                assert_eq!(lessons.len(), 1);
                assert_eq!(lessons[0].evidence_assignment_ids.len(), 2);
                assert_eq!((lessons[0].failures, lessons[0].successes), (1, 1));
                assert!(lessons[0].guidance.contains("gh-agent pr list"));
            } else {
                assert!(lessons.is_empty(), "{mode}");
            }
            match mode {
                "publish" | "no_base" => {
                    assert!(ticket.is_open());
                    assert_eq!(launches.len(), 2);
                    assert!(launches[1].contains("fix.txt"));
                    assert_eq!(
                        ticket.assignments[0].worktree_dir,
                        ticket.assignments[1].worktree_dir
                    );
                    assert_eq!(report.status, ReportStatus::Ready);
                    assert_eq!(
                        report.pull_request_url.as_deref(),
                        Some("https://github.com/acme/widget/pull/12")
                    );
                    assert!(
                        ticket
                            .follows
                            .iter()
                            .any(|follow| follow.thread_key == "github:pr:acme/widget#12")
                    );
                }
                "unpublished" => {
                    assert!(ticket.is_open());
                    assert_eq!(launches.len(), 2);
                    assert_eq!(report.status, ReportStatus::Blocked);
                    assert!(report.pull_request_url.is_none());
                    assert!(report.summary.contains("uncommitted"));
                }
                "stale_pr" => {
                    assert!(ticket.is_open());
                    assert_eq!(launches.len(), 2);
                    assert_eq!(report.status, ReportStatus::Blocked);
                    assert!(report.pull_request_url.is_none());
                    assert!(report.summary.contains("current commit"));
                }
                "question" => {
                    assert!(ticket.is_open());
                    assert_eq!(launches.len(), 1);
                    assert_eq!(report.status, ReportStatus::Waiting);
                    assert_eq!(
                        report.question.as_deref(),
                        Some("Could you upload the failing fixture?")
                    );
                }
                "read_only" => {
                    assert!(!ticket.is_open());
                    assert_eq!(launches.len(), 1);
                    assert_eq!(report.status, ReportStatus::Ready);
                    assert_eq!(report.summary, "The login setting is documented.");
                }
                _ => unreachable!(),
            }
        }
        drop(runtime);
        drop(engine);
        std::fs::remove_dir_all(scratch).unwrap();
    }
}

#[tokio::test]
async fn github_issue_defers_reports_only_from_the_current_attempt() {
    let config =
        NexusConfig::default_with_state_dir(std::env::temp_dir().join("nexus-issue-reports"));
    let (mut engine, ticket_id) = accept_issue(&config);
    let current = engine
        .state
        .tickets
        .get_mut(&ticket_id)
        .unwrap()
        .latest_assignment_mut()
        .unwrap();
    current.status = AssignmentStatus::Running;
    let assignment_id = current.id.clone();
    let state = SharedAppState {
        engine: Arc::new(Mutex::new(engine)),
        store: Arc::new(SqliteStore::open(Path::new(":memory:")).unwrap()),
        config: Arc::new(Mutex::new(config)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!(
        "http://{}/api/worker/report",
        listener.local_addr().unwrap()
    );
    let router = build_http_router(state.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::new();
    for (reported_id, report_status, status) in [
        (
            "previous-assignment",
            "ready",
            reqwest::StatusCode::CONFLICT,
        ),
        (&assignment_id, "progress", reqwest::StatusCode::OK),
        (&assignment_id, "ready", reqwest::StatusCode::OK),
    ] {
        let response = client
            .post(&endpoint)
            .json(&serde_json::json!({
                "ticket_id": ticket_id,
                "assignment_id": reported_id,
                "status": report_status,
                "summary": "The fix is complete",
                "pull_request_thread_key": "github:pr:acme/widget#999",
                "pull_request_url": "https://github.com/acme/widget/pull/999"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    {
        let engine = state.engine.lock().unwrap();
        let ticket = &engine.state.tickets[&ticket_id];
        let assignment = ticket.latest_assignment().unwrap();
        assert!(ticket.is_open());
        assert_eq!(assignment.status, AssignmentStatus::Running);
        let progress = assignment.latest_report.as_ref().unwrap();
        assert_eq!(progress.status, ReportStatus::Progress);
        assert!(progress.pull_request_url.is_none());
        assert_eq!(
            assignment.pending_report.as_ref().unwrap().status,
            ReportStatus::Ready
        );
        assert!(ticket.follows.is_empty());
    }
    server.abort();
}

#[tokio::test]
async fn github_issue_preserves_follow_ups_received_while_worker_is_running() {
    for first_turn_mode in ["publish", "read_only"] {
        let scratch = std::env::temp_dir().join(format!(
            "nexus-issue-running-followup-{}-{first_turn_mode}",
            std::process::id()
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let mut cfg = setup_issue_repo_and_mock_gh(&scratch, true, false);
        cfg.http_addr = addr.to_string();
        cfg.allowed_actors.insert("alice".to_owned());

        let store = Arc::new(SqliteStore::open(&scratch.join("nexus.db")).unwrap());
        let (mut engine, ticket_id) = accept_issue(&cfg);
        engine.state.accept_mode = Some(nexus::core::model::AcceptMode::Auto);
        let engine = Arc::new(Mutex::new(engine));
        let config = Arc::new(Mutex::new(cfg.clone()));

        let router = build_http_router(SharedAppState {
            engine: Arc::clone(&engine),
            store: Arc::clone(&store),
            config: Arc::clone(&config),
        });
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let mut runtime = NexusRuntime::new(
            Arc::clone(&engine),
            store,
            config,
            HeuristicJevClassifier,
            ConcurrentFollowUpWorker {
                first_turn_mode,
                api_base: format!("http://{addr}"),
                ticket_id: ticket_id.clone(),
                source_id: cfg.github.source_id.clone(),
                launches: Mutex::new(Vec::new()),
            },
        )
        .unwrap();

        runtime
            .drain_effects(&mut RuntimeTickSummary::default(), NOW)
            .await
            .unwrap();

        {
            let engine = engine.lock().unwrap();
            let ticket = &engine.state.tickets[&ticket_id];
            let launches = runtime.llm.launches.lock().unwrap();
            assert_eq!(
                launches.len(),
                2,
                "expected follow-up assignment to launch in mode {first_turn_mode}"
            );
            let second_prompt = &launches[1];
            let unread_section = second_prompt
                .split("## Unread Ticket Inputs")
                .nth(1)
                .expect("second assignment prompt must have Unread Ticket Inputs section");
            assert!(unread_section.contains("Also document the logout redirect"));
            assert!(unread_section.contains("And verify empty token handling"));
            assert!(
                !unread_section.contains("Fix the login crash"),
                "initial issue input should be marked read and moved to Prior Ticket History"
            );
            assert_eq!(ticket.assignments.len(), 2);
            assert_eq!(
                ticket.assignments[0].worktree_dir,
                ticket.assignments[1].worktree_dir
            );
            assert!(ticket.inputs.iter().all(|inp| inp.read_by_worker));
            assert!(ticket.is_open());
            assert_eq!(
                ticket
                    .latest_assignment()
                    .unwrap()
                    .latest_report
                    .as_ref()
                    .unwrap()
                    .pull_request_url
                    .as_deref(),
                Some("https://github.com/acme/widget/pull/12")
            );
        }

        server.abort();
        drop(runtime);
        drop(engine);
        std::fs::remove_dir_all(scratch).unwrap();
    }
}

#[tokio::test]
async fn pre_launch_follow_up_preserves_continuation_cap_and_broken_checkout_blocks_once() {
    // 1. Pre-launch follow-up + unpublished work must still cap at 2 launches (1 continuation).
    let scratch =
        std::env::temp_dir().join(format!("nexus-issue-prelaunch-cap-{}", std::process::id()));
    let cfg = setup_issue_repo_and_mock_gh(&scratch, true, false);
    let store = Arc::new(SqliteStore::open(&scratch.join("nexus.db")).unwrap());
    let (mut engine, ticket_id) = accept_issue(&cfg);
    let mut pre_launch = engine.state.triggers["issue-8"].clone();
    pre_launch.id = "pre-launch-follow".to_owned();
    pre_launch.external_id = "pre-launch-follow".to_owned();
    pre_launch.text = "Include edge-case test".to_owned();
    engine.receive_trigger(pre_launch, AdmissionStrength::Explicit);

    let engine = Arc::new(Mutex::new(engine));
    let mut runtime = NexusRuntime::new(
        Arc::clone(&engine),
        store,
        Arc::new(Mutex::new(cfg)),
        HeuristicJevClassifier,
        IssueWorker {
            mode: "unpublished",
            launches: Mutex::new(Vec::new()),
        },
    )
    .unwrap();
    runtime
        .drain_effects(&mut RuntimeTickSummary::default(), NOW)
        .await
        .unwrap();
    {
        let eng = engine.lock().unwrap();
        let launches = runtime.llm.launches.lock().unwrap();
        assert_eq!(
            launches.len(),
            2,
            "pre-launch follow-up must not grant a 3rd launch"
        );
        assert_eq!(eng.state.tickets[&ticket_id].assignments.len(), 2);
    }
    drop(runtime);
    drop(engine);
    std::fs::remove_dir_all(scratch).unwrap();

    // 2. Broken checkout (!valid) with queued DeliverInputs blocks once and keeps inputs unread.
    let scratch_bad = std::env::temp_dir().join(format!(
        "nexus-issue-broken-checkout-{}",
        std::process::id()
    ));
    // Keep the same local gh stub for both the acknowledgement and the blocked
    // report. Only remove the checkout mapping under test.
    let mut cfg_bad = setup_issue_repo_and_mock_gh(&scratch_bad, false, false);
    cfg_bad.repositories.clear();
    let store_bad = Arc::new(SqliteStore::open(&scratch_bad.join("nexus.db")).unwrap());
    let (mut engine_bad, bad_ticket_id) = accept_issue(&cfg_bad);
    let mut follow = engine_bad.state.triggers["issue-8"].clone();
    follow.id = "queued-before-fail".to_owned();
    follow.external_id = "queued-before-fail".to_owned();
    engine_bad.receive_trigger(follow, AdmissionStrength::Explicit);

    let engine_bad = Arc::new(Mutex::new(engine_bad));
    let mut runtime_bad = NexusRuntime::new(
        Arc::clone(&engine_bad),
        store_bad,
        Arc::new(Mutex::new(cfg_bad)),
        HeuristicJevClassifier,
        IssueWorker {
            mode: "publish",
            launches: Mutex::new(Vec::new()),
        },
    )
    .unwrap();
    runtime_bad
        .drain_effects(&mut RuntimeTickSummary::default(), NOW)
        .await
        .unwrap();
    {
        let eng = engine_bad.lock().unwrap();
        let ticket = &eng.state.tickets[&bad_ticket_id];
        assert_eq!(
            ticket.assignments.len(),
            1,
            "must not re-launch immediately into broken checkout"
        );
        assert_eq!(
            ticket
                .latest_assignment()
                .unwrap()
                .latest_report
                .as_ref()
                .unwrap()
                .status,
            ReportStatus::Blocked
        );
        assert!(ticket.inputs.iter().all(|inp| !inp.read_by_worker));
    }
    drop(runtime_bad);
    drop(engine_bad);
    std::fs::remove_dir_all(scratch_bad).unwrap();
}
