use axum::body::{Body, BodyDataStream, to_bytes};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{AdmissionStrength, SourceKindId, TaskKind, Trigger};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::workers::driver::{
    WorkerLaunchContext, WorkerTraceStep, append_worker_trace_step, run_pi_native_worker,
};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::timeout;
use tower::ServiceExt;

const NOW: &str = "2026-10-03T12:00:00Z";

fn accept(engine: &mut Engine, id: &str) -> String {
    engine.receive_trigger(
        Trigger {
            id: id.into(),
            source_id: "local".into(),
            source_kind: SourceKindId::Slack,
            external_id: id.into(),
            thread_key: id.into(),
            actor_id: "tester".into(),
            actor_is_bot: false,
            addressed_agent: true,
            text: "Check this change".into(),
            at: NOW.into(),
            reply_channel: None,
            reply_to_trigger_id: None,
            inline_target: None,
            meta: Default::default(),
        },
        AdmissionStrength::Explicit,
    );
    engine
        .accept_ticket(
            id,
            "Test",
            None,
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            NOW,
        )
        .unwrap()
}

struct Fixture {
    dir: PathBuf,
    ticket: String,
    assignment: String,
    app: SharedAppState,
}

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "nexus-stream-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        let mut engine = Engine::new("worktrees");
        let ticket = accept(&mut engine, "first");
        let assignment = engine.state.tickets[&ticket]
            .latest_assignment()
            .unwrap()
            .id
            .clone();
        let store = SqliteStore::open_in_memory().unwrap();
        store.save_engine_state(&engine.state, NOW).unwrap();
        let restored = Engine::from_state(store.load_engine_state().unwrap().unwrap());
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(restored)),
            store: Arc::new(store),
            config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(dir.clone()))),
        };
        Self {
            dir,
            ticket,
            assignment,
            app,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir
            .join("traces")
            .join(format!("{}.jsonl", self.assignment))
    }

    fn append(&self, seq: &mut usize, kind: &str, title: &str, detail: &str) -> u64 {
        append_worker_trace_step(
            &self.dir,
            seq,
            &self.assignment,
            &self.ticket,
            kind,
            title,
            detail,
        );
        fs::metadata(self.path()).unwrap().len()
    }

    async fn get(&self, uri: String, id: Option<&str>) -> Response {
        let mut req = Request::get(uri);
        if let Some(id) = id {
            req = req.header("Last-Event-ID", id);
        }
        build_http_router(self.app.clone())
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn snapshot(&self) -> Value {
        let response = self
            .get(format!("/api/worker/trace?ticket_id={}", self.ticket), None)
            .await;
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn url(&self) -> String {
        format!(
            "/api/worker/trace/stream?ticket_id={}&assignment_id={}",
            self.ticket, self.assignment
        )
    }

    async fn stream(&self, cursor: u64, last: Option<u64>) -> BodyDataStream {
        let response = self
            .get(
                format!("{}&cursor={cursor}", self.url()),
                last.map(|s| s.to_string()).as_deref(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        response.into_body().into_data_stream()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

async fn frame(stream: &mut BodyDataStream) -> String {
    let bytes = timeout(Duration::from_secs(3), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn delta(stream: &mut BodyDataStream, cursor: u64) -> Value {
    let event = frame(stream).await;
    assert!(!event.contains("private"), "{event}");
    let mut lines = event.lines();
    assert_eq!(lines.next().unwrap(), format!("id: {cursor}"));
    let value: Value =
        serde_json::from_str(lines.next().unwrap().strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(value["cursor"], cursor);
    assert_eq!(value.as_object().unwrap().len(), 8);
    value
}

#[tokio::test]
async fn stream_replays_after_byte_cursor() {
    let f = Fixture::new();
    let mut seq = 0;
    f.append(&mut seq, "launch", "private prompt", "private prompt");
    let first = f.append(
        &mut seq,
        "tool_call",
        "调用工具: read_file",
        r#"{"path":"src/测试.rs"}"#,
    );
    let snapshot = f.snapshot().await;
    assert_eq!(
        snapshot["live"],
        json!({"assignment_id": f.assignment, "cursor": first})
    );
    let mut stream = f.stream(0, None).await;
    let read = delta(&mut stream, first).await;
    assert_eq!(read, snapshot["steps"][1]["delta"]);
    assert_eq!(read["kind"], "tool_execution");
    assert_eq!(read["tool"], "read_file");
    assert_eq!(read["path"], "src/测试.rs");
    drop(stream);

    f.append(
        &mut seq,
        "thinking",
        "private reasoning",
        "private reasoning",
    );
    let start = f.append(
        &mut seq,
        "tool_call",
        "开始执行命令: cargo test private",
        "private args",
    );
    let finish = f.append(
        &mut seq,
        "tool_result",
        "命令执行完成 (exit=101): cargo test private",
        "private log",
    );
    let usage = f.append(
        &mut seq,
        "usage",
        "private",
        r#"{"total_tokens":500,"extra":"private"}"#,
    );
    // The initial cursor bridges the snapshot/request gap. A reconnect uses
    // Last-Event-ID even when the original URL still carries the older offset.
    let mut stream = f.stream(first, None).await;
    assert_eq!(delta(&mut stream, start).await["kind"], "verification");
    drop(stream);
    let mut stream = f.stream(first, Some(start)).await;
    let check = delta(&mut stream, finish).await;
    assert_eq!(check["kind"], "verification");
    assert_eq!(check["exit_code"], 101);
    let stats = delta(&mut stream, usage).await;
    assert_eq!(stats["kind"], "usage");
    assert!(stats["title"].as_str().unwrap().contains("500"));
}

#[tokio::test]
async fn partial_jsonl_waits_for_newline() {
    let f = Fixture::new();
    let first = f.append(&mut 0, "tool_call", "调用工具: read_file", "{}");
    let bytes = serde_json::to_vec(&WorkerTraceStep {
        at: NOW.into(),
        assignment_id: f.assignment.clone(),
        ticket_id: f.ticket.clone(),
        seq: 2,
        kind: "tool_call".into(),
        title: "调用工具: edit_file".into(),
        detail: r#"{"path":"src/测试.rs","replacement":"private"}"#.into(),
    })
    .unwrap();
    let mut writer = fs::OpenOptions::new().append(true).open(f.path()).unwrap();
    let cut = bytes.iter().position(|b| !b.is_ascii()).unwrap() + 1;
    writer.write_all(&bytes[..cut]).unwrap();
    let mut stream = f.stream(first, None).await;
    assert!(
        timeout(Duration::from_millis(320), stream.next())
            .await
            .is_err()
    );
    writer.write_all(&bytes[cut..]).unwrap();
    assert!(
        timeout(Duration::from_millis(320), stream.next())
            .await
            .is_err()
    );
    assert_eq!(f.snapshot().await["live"]["cursor"], first);
    writer.write_all(b"\n").unwrap();
    let edit = delta(&mut stream, first + bytes.len() as u64 + 1).await;
    assert_eq!(edit["kind"], "file_change");
    assert_eq!(edit["path"], "src/测试.rs");
}

#[tokio::test]
async fn fallback_sequence_reset_preserves_events() {
    let f = Fixture::new();
    let mut stream = f.stream(0, None).await; // pending assignment without a file
    let error = f.append(&mut 0, "error", "pi-native LLM 调用失败", "private");
    assert_eq!(delta(&mut stream, error).await["kind"], "terminal");
    let mut seq = 0;
    let change = f.append(
        &mut seq,
        "tool_result",
        "文件变更 (file_change)",
        r#"{"changes":[{"path":"lib.rs","diff":"private"}]}"#,
    );
    let finish = f.append(
        &mut seq,
        "finish",
        "Worker 执行结束 (status=Ready, code=Some(0))",
        "private",
    );
    f.app
        .engine
        .lock()
        .unwrap()
        .stop_ticket(&f.ticket, "done", NOW)
        .unwrap();
    let file = delta(&mut stream, change).await;
    assert_eq!(file["path"], "lib.rs");
    assert_eq!(delta(&mut stream, finish).await["exit_code"], 0);
    assert_eq!(frame(&mut stream).await, "event: end\ndata: ended\n\n");
    assert!(stream.next().await.is_none());
    let snapshot = f.snapshot().await;
    assert!(snapshot["live"].is_null());
    assert_eq!(snapshot["steps"][0]["seq"], snapshot["steps"][1]["seq"]);
}

#[tokio::test]
async fn foreign_assignment_is_rejected() {
    let f = Fixture::new();
    f.append(&mut 0, "tool_call", "调用工具: read_file", "{}");
    let other = accept(&mut f.app.engine.lock().unwrap(), "other");
    let url = format!(
        "/api/worker/trace/stream?ticket_id={other}&assignment_id={}",
        f.assignment
    );
    assert_eq!(f.get(url, None).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        f.get(f.url(), Some("bad")).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        f.get(f.url(), Some("2")).await.status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
}

#[tokio::test]
async fn replacement_ends_the_old_stream_without_following_the_new_log() {
    let f = Fixture::new();
    let mut stream = f.stream(0, None).await;
    assert!(
        timeout(Duration::from_millis(50), stream.next())
            .await
            .is_err()
    );
    let replacement = f
        .app
        .engine
        .try_lock()
        .unwrap()
        .switch_execution_target(
            &f.ticket,
            TaskKind::QuickCode.default_target(),
            "switch",
            "",
            NOW,
        )
        .unwrap();
    append_worker_trace_step(
        &f.dir,
        &mut 0,
        &replacement,
        &f.ticket,
        "tool_call",
        "调用工具: read_file",
        "{}",
    );
    assert_eq!(frame(&mut stream).await, "event: end\ndata: replaced\n\n");
    assert!(stream.next().await.is_none());
    assert_eq!(f.snapshot().await["live"]["assignment_id"], replacement);
}

#[tokio::test]
async fn native_background_verification_preserves_exit_after_long_output() {
    struct LocalWorker;
    impl LlmClient for LocalWorker {
        async fn complete(
            &self,
            _: &LlmCompletionRequest,
        ) -> anyhow::Result<LlmCompletionResponse> {
            // Use a local shell function so this test never invokes a package manager.
            let command =
                "function cargo { printf 'private%05000d\\n' 1; sleep 0.1; return 7; }; cargo test";
            let call = |name: &str, arguments| LlmToolCall {
                id: name.into(),
                name: name.into(),
                arguments,
            };
            Ok(LlmCompletionResponse {
                content: "private reasoning".into(),
                tool_calls: vec![
                    call("run_command", json!({"command": command})),
                    call("job_output", json!({"job_id": "job-1", "wait_seconds": 3})),
                    call(
                        "worker_report",
                        json!({"status": "failed", "summary": "private"}),
                    ),
                ],
            })
        }
    }

    let f = Fixture::new();
    let ctx = WorkerLaunchContext {
        ticket_id: f.ticket.clone(),
        assignment_id: f.assignment.clone(),
        target: TaskKind::QuickCode.default_target(),
        worktree_dir: f.dir.clone(),
        state_dir: f.dir.clone(),
        api_url: String::new(),
        prompt: "private prompt".into(),
        max_turns: 1,
        github_issue: false,
        progress_tx: None,
    };
    run_pi_native_worker(&LocalWorker, &ctx, Duration::ZERO)
        .await
        .unwrap();
    let snapshot = f.snapshot().await;
    let steps = snapshot["steps"].as_array().unwrap();
    let checks = steps
        .iter()
        .filter(|step| step["delta"]["kind"] == "verification")
        .collect::<Vec<_>>();
    assert_eq!(checks.len(), 3);
    assert!(
        checks[1]["delta"]["title"]
            .as_str()
            .unwrap()
            .contains("后台运行")
    );
    let result: Value = serde_json::from_str(checks[2]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(result["output"].as_str().unwrap().len(), 4000);
    let mut stream = f
        .stream(checks[1]["delta"]["cursor"].as_u64().unwrap(), None)
        .await;
    let _ = frame(&mut stream).await; // job_output call
    let completed = delta(&mut stream, checks[2]["delta"]["cursor"].as_u64().unwrap()).await;
    assert_eq!(completed["kind"], "verification");
    assert_eq!(completed["exit_code"], 7);
}

#[tokio::test]
async fn malformed_and_misfiled_records_are_skipped_without_shifting_offsets() {
    let f = Fixture::new();
    f.append(&mut 0, "launch", "private", "private");
    fs::OpenOptions::new()
        .append(true)
        .open(f.path())
        .unwrap()
        .write_all(b"bad record\xff\n")
        .unwrap();
    append_worker_trace_step(
        &f.dir,
        &mut 0,
        &f.assignment,
        "other-ticket",
        "tool_call",
        "调用工具: read_file",
        r#"{"path":"private"}"#,
    );
    let check = f.append(
        &mut 0,
        "tool_call",
        "调用工具: run_command",
        r#"{"CommandLine":"/bin/sh -lc 'cd web && npm run build --private'"}"#,
    );
    let tool = f.append(
        &mut 0,
        "tool_result",
        "工具完成: read_file",
        r#"{"path":"private","exit_code":9}"#,
    );
    let mut stream = f.stream(0, None).await;
    let build = delta(&mut stream, check).await;
    assert_eq!(build["kind"], "verification");
    assert!(build["title"].as_str().unwrap().contains("npm run build"));
    let read = delta(&mut stream, tool).await;
    assert_eq!(read["tool"], "read_file");
    assert!(read["path"].is_null() && read["exit_code"].is_null());
    let snapshot = f.snapshot().await;
    assert_eq!(snapshot["steps"].as_array().unwrap().len(), 3);
    assert_eq!(snapshot["live"]["cursor"], tool);
}
