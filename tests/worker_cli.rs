use axum::{Router, body::Bytes, http::StatusCode};
use serde_json::{Value, json};
use std::process::Output;
use tokio::{net::TcpListener, process::Command};

async fn worker(url: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nexus"))
        .env("NEXUS_API_URL", url)
        .env("NEXUS_TICKET_ID", "test-ticket")
        .env("TOKIO_WORKER_THREADS", "1")
        .arg("worker")
        .args(args)
        .output()
        .await
        .unwrap()
}

async fn serve(router: Router) -> String {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    url
}

#[tokio::test]
async fn misspelled_status_cannot_reach_the_daemon() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let url = serve(Router::new().fallback(move || async move {
        tx.send(()).unwrap();
        "unexpected request"
    }))
    .await;
    let result = worker(
        &url,
        &["report", "--status", "blockd", "--summary", "unfinished"],
    )
    .await;
    assert!(!result.status.success());
    assert!(rx.try_recv().is_err());
    let error = String::from_utf8_lossy(&result.stderr);
    for word in [
        "blockd", "ready", "blocked", "failed", "waiting", "dropped", "progress",
    ] {
        assert!(error.contains(word), "{error}");
    }
}

#[tokio::test]
async fn report_defaults_to_ready_and_preserves_explicit_status() {
    let url = serve(Router::new().fallback(|body: Bytes| async move { body })).await;
    for status in [
        "", "progress", "ready", "waiting", "blocked", "failed", "dropped",
    ] {
        let mut args = vec!["report", "--summary", "test"];
        if !status.is_empty() {
            args.extend(["--status", status]);
        }
        let output = worker(&url, &args).await;
        assert!(output.status.success(), "{output:?}");
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            payload["status"],
            if status.is_empty() { "ready" } else { status }
        );
    }
}

#[tokio::test]
async fn worker_commands_propagate_http_and_application_errors() {
    let commands: &[&[&str]] = &[
        &["report", "--summary", "test"],
        &["read", "ticket/test-ticket"],
        &["handback", "trigger", "--reason", "test"],
        &[
            "switch-target",
            "--harness",
            "codex",
            "--provider",
            "sample",
            "--model",
            "test",
            "--reason",
            "test",
        ],
    ];
    for (code, body, success) in [
        (StatusCode::OK, json!({"ok":true}).to_string(), true),
        (
            StatusCode::OK,
            json!({"resource":"ticket"}).to_string(),
            true,
        ),
        (
            StatusCode::OK,
            json!({"ok":false,"error":"rejected"}).to_string(),
            false,
        ),
        (
            StatusCode::FORBIDDEN,
            json!({"error":"rejected"}).to_string(),
            false,
        ),
        (StatusCode::BAD_GATEWAY, "rejected by proxy".into(), false),
    ] {
        let response = body.clone();
        let url = serve(Router::new().fallback(move || async move { (code, response) })).await;
        for args in commands {
            let result = worker(&url, args).await;
            assert_eq!(result.status.success(), success, "{args:?} {result:?}");
            if success {
                assert_eq!(
                    serde_json::from_slice::<Value>(&result.stdout).unwrap(),
                    serde_json::from_str::<Value>(&body).unwrap()
                );
            } else {
                assert!(
                    String::from_utf8_lossy(&result.stderr).contains("rejected"),
                    "{result:?}"
                );
            }
        }
    }
}
