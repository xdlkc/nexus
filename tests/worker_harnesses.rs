use nexus::core::gate::parse_inline_target_directive;
use nexus::core::model::{ExecutionTarget, HarnessKind, ReportStatus, ThinkEffort};
use nexus::router::llm::{
    LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall,
};
use nexus::workers::dispatcher::{LaunchPriority, WorkerSlots};
use nexus::workers::driver::{
    BackgroundJobManager, WorkerLaunchContext, agy_effort_flag, build_cli_harness_spec,
    is_sensitive_env_key, read_worker_trace_steps, run_cli_harness_worker, run_pi_native_worker,
};
use nexus::workers::worktree::{capture_git_status_diff, prepare_worktree};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

#[test]
fn worker_slots_reserves_one_slot_for_human_wakeups() {
    let mut slots = WorkerSlots::new(4);
    assert!(slots.try_acquire("asg-1", LaunchPriority::General));
    assert!(slots.try_acquire("asg-2", LaunchPriority::General));
    assert!(slots.try_acquire("asg-3", LaunchPriority::General));

    // 4th slot is reserved for HumanWakeup, so General launch is rejected
    assert!(!slots.try_acquire("asg-4-general", LaunchPriority::General));

    // HumanWakeup can acquire the reserved 4th slot!
    assert!(slots.try_acquire("asg-4-human", LaunchPriority::HumanWakeup));
    assert_eq!(slots.active_count(), 4);

    slots.release("asg-1");
    assert_eq!(slots.active_count(), 3);
}

#[test]
fn cli_harness_specs_map_think_effort_and_scrub_credentials() {
    assert!(is_sensitive_env_key("GITHUB_TOKEN"));
    assert!(is_sensitive_env_key("FEISHU_APP_SECRET"));
    assert!(is_sensitive_env_key("SSH_PRIVATE_KEY"));
    assert!(!is_sensitive_env_key("ANTHROPIC_API_KEY"));
    assert!(!is_sensitive_env_key("NEXUS_TICKET_ID"));
    assert!(!is_sensitive_env_key("PATH"));

    let base_ctx = WorkerLaunchContext {
        ticket_id: "tkt-1".to_owned(),
        assignment_id: "asg-tkt-1-1".to_owned(),
        target: ExecutionTarget {
            harness: HarnessKind::ClaudeCode,
            provider: "anthropic".to_owned(),
            model: "claude-opus-4-6".to_owned(),
            think_effort: ThinkEffort::Xhigh,
        },
        worktree_dir: "/tmp/wt-1".into(),
        state_dir: "/tmp/nexus-state".into(),
        api_url: "http://127.0.0.1:3082".to_owned(),
        prompt: "Fix bug".to_owned(),
        max_turns: 4,
        github_issue: false,
        progress_tx: None,
    };

    // 1. Claude Code maps Xhigh -> --effort max
    let claude_spec = build_cli_harness_spec(&base_ctx);
    assert_eq!(claude_spec.program, "claude");
    assert!(claude_spec.args.windows(2).any(|w| w == ["--effort", "max"]));

    // 2. Codex maps High -> -c model_reasoning_effort="high"
    let mut codex_ctx = base_ctx.clone();
    codex_ctx.target = ExecutionTarget {
        harness: HarnessKind::Codex,
        provider: "openai-codex".to_owned(),
        model: "gpt-5.6-sol".to_owned(),
        think_effort: ThinkEffort::High,
    };
    let codex_spec = build_cli_harness_spec(&codex_ctx);
    assert_eq!(codex_spec.program, "codex");
    assert!(
        codex_spec
            .args
            .contains(&"model_reasoning_effort=\"high\"".to_owned())
    );

    // 3. PiRpc sends JSONL set_thinking_level + prompt over stdin
    let mut pi_rpc_ctx = base_ctx.clone();
    pi_rpc_ctx.target = ExecutionTarget {
        harness: HarnessKind::PiRpc,
        provider: "anthropic".to_owned(),
        model: "claude-sonnet-4-6".to_owned(),
        think_effort: ThinkEffort::Medium,
    };
    let pi_rpc_spec = build_cli_harness_spec(&pi_rpc_ctx);
    assert_eq!(pi_rpc_spec.program, "pi");
    assert_eq!(pi_rpc_spec.stdin_lines.len(), 2);
    assert!(pi_rpc_spec.stdin_lines[0].contains("\"set_thinking_level\""));
    assert!(pi_rpc_spec.stdin_lines[1].contains("\"prompt\""));

    // 4. OpenCode passes --model <provider>/<model>
    let mut opencode_ctx = base_ctx.clone();
    opencode_ctx.target = ExecutionTarget {
        harness: HarnessKind::Opencode,
        provider: "anthropic".to_owned(),
        model: "claude-sonnet-4-6".to_owned(),
        think_effort: ThinkEffort::Low,
    };
    let opencode_spec = build_cli_harness_spec(&opencode_ctx);
    assert_eq!(opencode_spec.program, "opencode");
    assert!(
        opencode_spec
            .args
            .windows(2)
            .any(|w| w == ["--model", "anthropic/claude-sonnet-4-6"])
    );

    // 5. Antigravity CLI (`agy`) parses aliases/directives and builds compliant headless flags
    assert_eq!(HarnessKind::parse("agy"), Some(HarnessKind::Agy));
    assert_eq!(HarnessKind::parse("antigravity"), Some(HarnessKind::Agy));
    let (clean, parsed_target) = parse_inline_target_directive("[agy:gemini-4-hydrogen:low] check repo");
    assert_eq!(clean, "check repo");
    assert_eq!(parsed_target.as_ref().and_then(|t| t.harness), Some(HarnessKind::Agy));
    assert_eq!(parsed_target.as_ref().and_then(|t| t.model.as_deref()), Some("gemini-4-hydrogen"));
    assert_eq!(parsed_target.as_ref().and_then(|t| t.think_effort), Some(ThinkEffort::Low));

    assert_eq!(agy_effort_flag("gemini-4-hydrogen", ThinkEffort::Low), Some("low"));
    assert_eq!(agy_effort_flag("gemini-4-carbon-high", ThinkEffort::Xhigh), None);
    assert_eq!(agy_effort_flag("gemini-pro-orchestrator", ThinkEffort::High), None);
    assert_eq!(agy_effort_flag("Orchestrator (Neon)", ThinkEffort::High), None);

    let mut agy_base_ctx = base_ctx.clone();
    agy_base_ctx.target = ExecutionTarget {
        harness: HarnessKind::Agy,
        provider: "google".to_owned(),
        model: "gemini-4-hydrogen".to_owned(),
        think_effort: ThinkEffort::Low,
    };
    let agy_base_spec = build_cli_harness_spec(&agy_base_ctx);
    assert_eq!(agy_base_spec.program, "agy");
    assert!(agy_base_spec.args.windows(2).any(|w| w == ["-p", "Fix bug"]));
    assert!(agy_base_spec.args.windows(2).any(|w| w == ["--output-format", "stream-json"]));
    assert!(agy_base_spec.args.windows(2).any(|w| w == ["--mode", "auto"]));
    assert!(agy_base_spec.args.contains(&"--disable-slash-commands".to_owned()));
    assert!(agy_base_spec.args.windows(2).any(|w| w == ["--model", "gemini-4-hydrogen"]));
    assert!(agy_base_spec.args.windows(2).any(|w| w == ["--effort", "low"]));
    for forbidden in [
        "--dangerously-skip-permissions",
        "--cloud_code_endpoint",
        "--override_user_agent_name",
        "--use_stubby_auth",
    ] {
        assert!(!agy_base_spec.args.iter().any(|arg| arg == forbidden));
    }

    let mut agy_suffixed_ctx = base_ctx;
    agy_suffixed_ctx.target = ExecutionTarget {
        harness: HarnessKind::Agy,
        provider: "google".to_owned(),
        model: "gemini-4-carbon-high".to_owned(),
        think_effort: ThinkEffort::Xhigh,
    };
    let agy_suffixed_spec = build_cli_harness_spec(&agy_suffixed_ctx);
    assert!(agy_suffixed_spec.args.windows(2).any(|w| w == ["--model", "gemini-4-carbon-high"]));
    assert!(!agy_suffixed_spec.args.iter().any(|arg| arg == "--effort"));
}

#[tokio::test]
async fn agy_driver_parses_stream_json_events_traces_and_statuses() {
    let root = std::env::temp_dir().join(format!("nexus-agy-driver-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let worker_bin = root.join("worker-bin");
    let worktree = root.join("wt");
    std::fs::create_dir_all(&worker_bin).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let agy_bin = worker_bin.join("agy");
    std::fs::write(
        &agy_bin,
        r#"#!/bin/sh
case "$FAKE_AGY_MODE" in
  success)
    echo '{"event":"init","conversation_id":"c1","init":{"model":"gemini-4-carbon-high","cwd":"."}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"c1","step_index":0,"state":"DONE","step_type":"user_input"}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"c1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"正在检查"}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"c1","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"代码和测试用例。"}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"c1","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"cargo test"}}}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"c1","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","output":"test result: ok"}}}'
    echo '{"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"Fixed bug and opened https://github.com/acme/widget/pull/42","duration_seconds":1.2,"num_turns":1,"usage":{"total_tokens":500}}}'
    exit 0
    ;;
  waiting)
    echo '{"event":"result","result":{"conversation_id":"c2","status":"WAITING","response":"Need clarification on API schema"}}'
    exit 0
    ;;
  error)
    echo '{"event":"result","result":{"conversation_id":"c3","status":"ERROR","response":"","error":"invalid model selection"}}'
    exit 1
    ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Test SUCCESS + stream-json tracing + progress forwarding + PR link extraction
    unsafe {
        std::env::set_var("FAKE_AGY_MODE", "success");
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ctx = WorkerLaunchContext {
        ticket_id: "tkt-agy".to_owned(),
        assignment_id: "asg-agy-1".to_owned(),
        target: ExecutionTarget {
            harness: HarnessKind::Agy,
            provider: "google".to_owned(),
            model: "gemini-4-carbon-high".to_owned(),
            think_effort: ThinkEffort::High,
        },
        worktree_dir: worktree.clone(),
        state_dir: root.clone(),
        api_url: "http://127.0.0.1:3082".to_owned(),
        prompt: "Check repo".to_owned(),
        max_turns: 4,
        github_issue: false,
        progress_tx: Some(tx),
    };
    let ok_res = run_cli_harness_worker(&ctx).await.unwrap();
    assert_eq!(ok_res.status, ReportStatus::Ready);
    assert!(ok_res.summary.contains("https://github.com/acme/widget/pull/42"));
    assert_eq!(
        ok_res.pull_request_url.as_deref(),
        Some("https://github.com/acme/widget/pull/42")
    );
    assert_eq!(
        ok_res.pull_request_thread_key.as_deref(),
        Some("github:pr:acme/widget#42")
    );
    let progress_note = rx.try_recv().unwrap();
    assert!(progress_note.contains("正在检查代码和测试用例。"));
    let steps = read_worker_trace_steps(&root, "asg-agy-1");
    let kinds: Vec<&str> = steps.iter().map(|s| s.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec!["launch", "thinking", "tool_call", "tool_result", "usage", "finish"]
    );

    // Test WAITING status
    unsafe {
        std::env::set_var("FAKE_AGY_MODE", "waiting");
    }
    let mut wait_ctx = ctx.clone();
    wait_ctx.assignment_id = "asg-agy-2".to_owned();
    wait_ctx.progress_tx = None;
    let wait_res = run_cli_harness_worker(&wait_ctx).await.unwrap();
    assert_eq!(wait_res.status, ReportStatus::Waiting);
    assert!(wait_res.summary.contains("Need clarification"));

    // Test ERROR status
    unsafe {
        std::env::set_var("FAKE_AGY_MODE", "error");
    }
    let mut err_ctx = ctx;
    err_ctx.assignment_id = "asg-agy-3".to_owned();
    err_ctx.progress_tx = None;
    let err_res = run_cli_harness_worker(&err_ctx).await.unwrap();
    assert_eq!(err_res.status, ReportStatus::Failed);
    assert!(err_res.summary.contains("invalid model selection"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
#[ignore = "Live read-only smoke test requiring locally authenticated `agy` CLI"]
async fn live_agy_read_only_smoke_test() {
    let probes = nexus::config::probe_environment();
    let agy_probe = probes.iter().find(|p| p.binary == "agy").unwrap();
    assert!(agy_probe.installed, "agy binary must be installed: {agy_probe:?}");

    let (_models, harnesses) = nexus::workers::catalog::load_all_harness_catalogs().await;
    let agy_catalog = &harnesses["agy"];
    assert_eq!(agy_catalog.default_provider, "google");
    assert!(!agy_catalog.providers["google"].is_empty());

    let root = std::env::temp_dir().join(format!("nexus-agy-live-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let worktree = root.join("wt");
    std::fs::create_dir_all(&worktree).unwrap();

    let ctx = WorkerLaunchContext {
        ticket_id: "tkt-live-agy".to_owned(),
        assignment_id: "asg-live-agy-1".to_owned(),
        target: ExecutionTarget {
            harness: HarnessKind::Agy,
            provider: "google".to_owned(),
            model: "gemini-4-hydrogen-low".to_owned(),
            think_effort: ThinkEffort::Low,
        },
        worktree_dir: worktree,
        state_dir: root.clone(),
        api_url: "http://127.0.0.1:3082".to_owned(),
        prompt: "Reply with exactly one word: pong".to_owned(),
        max_turns: 2,
        github_issue: false,
        progress_tx: None,
    };

    let result = run_cli_harness_worker(&ctx).await.unwrap();
    assert_eq!(result.status, ReportStatus::Ready);
    assert!(
        result.summary.to_ascii_lowercase().contains("pong"),
        "unexpected live agy summary: {}",
        result.summary
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn pi_native_downgrades_think_effort_after_edit_and_auto_backgrounds_slow_commands() {
    let tmp_root = std::env::temp_dir().join(format!("nexus-test-wt-{}", std::process::id()));
    let _ = tokio::fs::remove_dir_all(&tmp_root).await;
    tokio::fs::create_dir_all(&tmp_root).await.unwrap();

    struct RecordingLlm {
        efforts_seen: Mutex<Vec<ThinkEffort>>,
    }

    impl LlmClient for RecordingLlm {
        async fn complete(
            &self,
            request: &LlmCompletionRequest,
        ) -> anyhow::Result<LlmCompletionResponse> {
            let mut seen = self.efforts_seen.lock().unwrap();
            seen.push(request.think_effort);
            let turn = seen.len();
            if turn == 1 {
                // Turn 1 (Planning @ High): write a file -> triggers downgrade to Medium!
                Ok(LlmCompletionResponse {
                    content: "Writing fix".to_owned(),
                    tool_calls: vec![LlmToolCall {
                        id: "c1".to_owned(),
                        name: "write_file".to_owned(),
                        arguments: serde_json::json!({
                            "path": "src/fix.rs",
                            "content": "pub fn fixed() -> bool { true }\n"
                        }),
                    }],
                })
            } else {
                // Turn 2 (Implementation @ Medium): report ready with PR
                Ok(LlmCompletionResponse {
                    content: "Reporting ready".to_owned(),
                    tool_calls: vec![LlmToolCall {
                        id: "c2".to_owned(),
                        name: "worker_report".to_owned(),
                        arguments: serde_json::json!({
                            "status": "ready",
                            "summary": "Fixed parser issue and opened PR #7.",
                            "pull_request_thread_key": "github:pr:owner/nexus#7",
                            "pull_request_url": "https://github.com/owner/nexus/pull/7"
                        }),
                    }],
                })
            }
        }
    }

    let llm = RecordingLlm {
        efforts_seen: Mutex::new(Vec::new()),
    };
    let ctx = WorkerLaunchContext {
        ticket_id: "tkt-10".to_owned(),
        assignment_id: "asg-tkt-10-1".to_owned(),
        target: ExecutionTarget {
            harness: HarnessKind::PiNative,
            provider: "anthropic".to_owned(),
            model: "claude-sonnet-4-6".to_owned(),
            think_effort: ThinkEffort::High,
        },
        worktree_dir: tmp_root.clone(),
        state_dir: tmp_root.clone(),
        api_url: "http://127.0.0.1:3082".to_owned(),
        prompt: "Fix parser bug".to_owned(),
        max_turns: 4,
        github_issue: false,
        progress_tx: None,
    };

    let result = run_pi_native_worker(&llm, &ctx, std::time::Duration::from_millis(200))
        .await
        .unwrap();
    assert_eq!(result.status, ReportStatus::Ready);
    assert_eq!(
        result.pull_request_thread_key.as_deref(),
        Some("github:pr:owner/nexus#7")
    );

    // Verify Planning (High) -> Implementation (Medium) automatic downgrade!
    let efforts = llm.efforts_seen.lock().unwrap().clone();
    assert_eq!(efforts, vec![ThinkEffort::High, ThinkEffort::Medium]);

    // Also test BackgroundJobManager auto-backgrounding a slow command
    let mut jobs = BackgroundJobManager::new();
    let bg_res = jobs
        .run_or_background(
            "echo start-bg && sleep 1",
            &tmp_root,
            &BTreeMap::new(),
            std::time::Duration::from_millis(60),
        )
        .await
        .unwrap();
    assert_eq!(bg_res["backgrounded"], serde_json::json!(true));
    let job_id = bg_res["job_id"].as_str().unwrap().to_owned();
    let kill_res = jobs.kill_job(&job_id).await.unwrap();
    assert_eq!(kill_res["killed"], serde_json::json!(true));

    // Also verify git worktree status capture
    prepare_worktree(None, &tmp_root, "work-10").await.unwrap();
    let _ = capture_git_status_diff(&tmp_root).await;

    let _ = tokio::fs::remove_dir_all(&tmp_root).await;
}
