//! Real SOP CLI, loopback Axum, SQLite and adapter polling. No live credentials or services.
use chrono::{TimeDelta, Utc};
use nexus::adapters::feishu::parse_feishu_event_ndjson;
use nexus::config::{NexusConfig, ReleaseRiskPolicy};
use nexus::core::engine::{Engine, EngineState};
use nexus::core::model::{OutboxPurpose, OutboxStatus};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use nexus::sop::approval::{ApprovalRequest, ApprovalStatus};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const REPO: &str = "acme/widget";
const TAG: &str = "v1.2.3";
const HEAD: &str = "1111111111111111111111111111111111111111";
const NEXT: &str = "2222222222222222222222222222222222222222";

const GH: &str = r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$0.log"
head=$(cat "$0.head")
case "$*" in
  "pr view 7 "*)
    state=MERGED
    if [ -f "$0.open" ]; then state=OPEN; fi
    printf '{"state":"%s","url":"https://github.com/acme/widget/pull/7","isDraft":false,"baseRefName":"main","mergeCommit":{"oid":"%s"},"closingIssuesReferences":[],"statusCheckRollup":[],"changedFiles":1}\n' "$state" "$head" ;;
  *"/pulls/7/files"*) cat "$0.files" ;;
  *"git/ref/heads/main"*)
    printf '{"ref":"refs/heads/main","object":{"type":"commit","sha":"%s"}}\n' "$head" ;;
  *"matching-refs/tags/v1.2.3"*)
    if [ -f "$0.tag" ]; then
      printf '[{"ref":"refs/tags/v1.2.3","object":{"type":"commit","sha":"%s"}}]\n' "$(cat "$0.tag")"
    else printf '[]\n'; fi ;;
  *" POST repos/acme/widget/git/refs -f ref=refs/tags/v1.2.3 -f sha=$head")
    if [ -f "$0.fail" ]; then exit 1; fi
    printf '%s' "$head" > "$0.tag" ;;
  *" GET repos/acme/widget")
    repo=acme/widget
    if [ -f "$0.redirect" ]; then repo=acme/renamed; fi
    printf '{"default_branch":"main","full_name":"%s"}\n' "$repo" ;;
  *"/git/blobs/"*|*"raw+json"*"contents/.github/workflows/release.yml"*)
    printf "%s\n" "tags:" "github.ref_type == 'tag'" "gh release create test --draft" scripts/check-release-version.sh 'dist/*.zip' 'dist/*.dmg' dist/SHA256SUMS ;;
  *"contents/.github/workflows/release.yml"*) printf '{"sha":"%s"}\n' "$head" ;;
  *"contents/native/Info.plist"*)
    version=1.2.3
    if [ -f "$0.badversion" ]; then version=0.0.1; fi
    case "$*" in
      *raw+json*) printf "<key>CFBundleShortVersionString</key><string>%s</string>\n" "$version" ;;
      *) printf '{}\n' ;;
    esac ;;
  *"contents/package.json"*) printf 'gh: Not Found (HTTP 404)\n' >&2; exit 1 ;;
  *) printf 'unexpected gh call: %s\n' "$*" >&2; exit 2 ;;
esac
"#;

const IM: &str = r#"#!/bin/sh
set -eu
case "$*" in
  event*) if [ -f "$0.events" ]; then cat "$0.events"; fi ;;
  "api GET"*) printf '{"data":{"items":[]}}' ;;
  "chat message list"*) if [ -f "$0.messages" ]; then cat "$0.messages"; fi ;;
  "api POST"*|"chat +send-to-group"*|"chat +messages-send"*) printf '%s\n' "$*" >> "$0.sent" ;;
  *) exit 2 ;;
esac
"#;

fn script(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn key() -> String {
    let mut value = [0u8; 32];
    getrandom::fill(&mut value).unwrap();
    value.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(key: &str) -> String {
    Sha256::digest(key)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn policy(provider: &str) -> ReleaseRiskPolicy {
    serde_json::from_value(json!({
        "protected_commands": ["push-tag"],
        "authorized_reviewers": ["web:alice", format!("{provider}:reviewer")],
        "destination": {"kind": provider, "chat_id": "release"}
    }))
    .unwrap()
}

fn target() -> Value {
    json!({ "repo": REPO, "pr": 7, "tag": TAG, "commit_oid": HEAD })
}

struct NoRouter;
impl LlmClient for NoRouter {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        panic!("approval must not invoke the router")
    }
}

struct Fixture {
    root: PathBuf,
    app: SharedAppState,
    server: tokio::task::JoinHandle<()>,
    url: String,
    client: Client,
    operator: String,
    other: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    async fn new(policy: ReleaseRiskPolicy) -> Self {
        let root =
            std::env::temp_dir().join(format!("nexus-approval-{}", getrandom::u64().unwrap()));
        fs::create_dir(&root).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = NexusConfig::default_with_state_dir(root.clone());
        cfg.http_addr = listener.local_addr().unwrap().to_string();
        cfg.github.gh_bin = root.join("gh");
        cfg.feishu.lark_bin = root.join("lark");
        cfg.dingtalk.dws_bin = root.join("dws");
        cfg.feishu.chat_ids = vec!["release".into(), "general".into()];
        cfg.dingtalk.chat_ids = vec!["release".into()];
        cfg.allowed_actors.insert("ordinary".into());
        cfg.release_risk_policies
            .insert("Acme/Widget".into(), policy);
        cfg.save().unwrap();
        script(&cfg.github.gh_bin, GH);
        script(&cfg.feishu.lark_bin, IM);
        script(&cfg.dingtalk.dws_bin, IM);
        fs::write(root.join("gh.head"), HEAD).unwrap();
        let operator = key();
        let other = key();
        fs::write(
            root.join("approval-operators.json"),
            json!({
                (digest(&operator)): "alice", (digest(&other)): "bob"
            })
            .to_string(),
        )
        .unwrap();
        let url = format!("http://{}", cfg.http_addr);
        let app = SharedAppState {
            engine: Arc::new(Mutex::new(Engine::new("test"))),
            store: Arc::new(SqliteStore::open(&root.join("nexus.db")).unwrap()),
            config: Arc::new(Mutex::new(cfg)),
        };
        let router =
            build_http_router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            root,
            app,
            server,
            url,
            client: Client::builder().no_proxy().build().unwrap(),
            operator,
            other,
        }
    }

    fn runtime(&self) -> NexusRuntime<HeuristicJevClassifier, NoRouter> {
        NexusRuntime::new(
            self.app.engine.clone(),
            self.app.store.clone(),
            self.app.config.clone(),
            HeuristicJevClassifier,
            NoRouter,
        )
        .unwrap()
    }

    fn saved(&self) -> EngineState {
        self.app.store.load_engine_state().unwrap().unwrap()
    }

    fn restart_engine(&self) {
        *self.app.engine.lock().unwrap() = Engine::from_state(self.saved());
    }

    fn writes(&self) -> usize {
        fs::read_to_string(self.root.join("gh.log"))
            .unwrap()
            .lines()
            .filter(|line| line.contains("POST ") && line.contains("/git/refs"))
            .count()
    }

    async fn run(&self, extra: &[&str]) -> std::process::Output {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_nexus"))
            .env("TOKIO_WORKER_THREADS", "1")
            .args([
                "sop",
                "run",
                "--repo",
                REPO,
                "--goal",
                "release",
                "--pr",
                "7",
                "--tag",
                TAG,
                "--from",
                "push-tag",
                "--to",
                "push-tag",
                "--state-dir",
            ])
            .arg(&self.root)
            .args(extra)
            .output()
            .await
            .unwrap()
    }

    async fn push(&self, status: &str) -> String {
        let out = self.run(&["--allow-tag"]).await;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        let event: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
        assert_eq!(event["status"], status, "{stdout}");
        event["detail"].as_str().unwrap().to_owned()
    }

    async fn check(&self, target: Value) -> ApprovalRequest {
        let result: Value = self
            .client
            .post(format!("{}/api/sop/approvals", self.url))
            .json(&target)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        serde_json::from_value(result["approval"].clone()).unwrap()
    }

    async fn decide(&self, id: &str, action: &str, token: Option<&str>) -> StatusCode {
        let mut post = self
            .client
            .post(format!("{}/api/approvals/{id}/decide", self.url));
        if let Some(token) = token {
            post = post.bearer_auth(token);
        }
        post.json(&json!({"decision": action}))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn approve(&self, id: &str) {
        assert_eq!(
            self.decide(id, "approve", Some(&self.operator)).await,
            StatusCode::OK
        );
    }

    async fn list(&self) -> Value {
        self.client
            .get(format!("{}/api/approvals", self.url))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn approvals(&self) -> Vec<ApprovalRequest> {
        let reply = self.list().await;
        serde_json::from_value(reply["approvals"].clone()).unwrap()
    }
}

#[tokio::test]
async fn protected_release_waits_before_git_ref_write() {
    let f = Fixture::new(policy("feishu")).await;
    let out = f.run(&["--allow-publish"]).await;
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--allow-tag"));
    for marker in ["gh.open", "gh.badversion", "gh.redirect"] {
        fs::write(f.root.join(marker), "").unwrap();
        assert!(!f.run(&["--allow-tag"]).await.status.success());
        fs::remove_file(f.root.join(marker)).unwrap();
    }
    assert!(f.approvals().await.is_empty());
    let wait = f.push("waiting").await;
    let request = f.approvals().await.pop().unwrap();
    assert!(wait.contains(&request.id));
    assert_eq!(request.status, ApprovalStatus::Pending);
    assert_eq!(request.risk_reasons, ["Protected command push-tag"]);
    assert_eq!(request.commit_oid, HEAD);
    assert_eq!(f.push("waiting").await, wait);
    assert_eq!(f.saved().approvals.len(), 1);
    assert_eq!(f.saved().outbox.len(), 1);
    assert_eq!(f.writes(), 0);

    f.approve(&request.id).await;
    assert_eq!(f.writes(), 0);
    f.restart_engine();
    assert!(f.push("completed").await.contains(&request.id));
    assert_eq!(fs::read_to_string(f.root.join("gh.tag")).unwrap(), HEAD);
    f.push("completed").await; // existing matching tags need no new authorization
    assert_eq!(f.writes(), 1);
    let state = f.saved();
    assert_eq!(state.approvals.len(), 1);
    let spent = &state.approvals[&request.id];
    assert_eq!(spent.decided_by.as_deref(), Some("web:alice"));
    assert!(spent.consumed_at >= spent.decided_at && spent.decided_at.is_some());
    assert_eq!(spent.status, ApprovalStatus::Consumed);
}

#[tokio::test]
async fn changed_commit_invalidates_grant() {
    let f = Fixture::new(policy("feishu")).await;
    let first = f.check(target()).await;
    f.approve(&first.id).await;
    fs::write(f.root.join("gh.head"), NEXT).unwrap();
    f.push("waiting").await;
    let changed = f.approvals().await;
    assert_eq!(changed[0].commit_oid, NEXT);
    assert_ne!(changed[0].id, first.id);
    assert_eq!(changed[1].status, ApprovalStatus::Superseded);
    fs::write(f.root.join("gh.head"), HEAD).unwrap();
    f.push("waiting").await;
    assert_ne!(f.approvals().await[0].id, first.id);
    assert_eq!(f.writes(), 0);
}

#[tokio::test]
async fn approval_can_be_consumed_once() {
    let f = Fixture::new(policy("feishu")).await;
    let request = f.check(target()).await;
    f.approve(&request.id).await;
    let mut another_tag = target();
    another_tag["tag"] = json!("v1.2.4");
    assert_eq!(f.check(another_tag).await.status, ApprovalStatus::Pending);
    let (a, b) = tokio::join!(f.check(target()), f.check(target()));
    let consumed: Vec<_> = [a, b]
        .into_iter()
        .filter(|r| r.status == ApprovalStatus::Consumed)
        .collect();
    assert_eq!(consumed.len(), 1);
    assert_eq!(consumed[0].id, request.id);
    f.restart_engine();
    assert_eq!(f.check(target()).await.status, ApprovalStatus::Pending);
    assert_eq!(
        f.decide(&request.id, "approve", Some(&f.operator)).await,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn failed_github_write_needs_a_new_human_decision() {
    let f = Fixture::new(policy("feishu")).await;
    let first = f.check(target()).await;
    f.approve(&first.id).await;
    fs::write(f.root.join("gh.fail"), "").unwrap();
    assert!(!f.run(&["--allow-tag"]).await.status.success());
    assert_eq!(f.writes(), 1);
    assert_eq!(
        f.saved().approvals[&first.id].status,
        ApprovalStatus::Consumed
    );
    fs::remove_file(f.root.join("gh.fail")).unwrap();
    f.restart_engine();
    f.push("waiting").await;
    assert_eq!(f.writes(), 1);
    let retry = f.check(target()).await;
    assert_ne!(retry.id, first.id);
    f.approve(&retry.id).await;
    f.push("completed").await;
    assert_eq!(f.writes(), 2);
}

#[tokio::test]
async fn web_decisions_require_independent_credentials_and_an_allowlisted_operator() {
    let f = Fixture::new(policy("feishu")).await;
    let request = f.check(target()).await;
    assert_eq!(f.list().await["approvals"][0]["web_enabled"], true);
    for (token, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some(key()), StatusCode::UNAUTHORIZED),
        (Some(f.other.clone()), StatusCode::FORBIDDEN),
    ] {
        assert_eq!(
            f.decide(&request.id, "approve", token.as_deref()).await,
            status
        );
    }
    let forged = f
        .client
        .post(format!("{}/api/approvals/{}/decide", f.url, request.id))
        .bearer_auth(&f.operator)
        .json(&json!({"decision":"approve", "decided_by":"web:mallory"}))
        .send()
        .await
        .unwrap();
    assert!(forged.status().is_client_error());
    for path in ["config", "overview?toolchain=false", "approvals", "state"] {
        let body = f
            .client
            .get(format!("{}/api/{path}", f.url))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!body.contains(&f.operator) && !body.contains(&digest(&f.operator)));
    }
    assert_eq!(f.check(target()).await.status, ApprovalStatus::Pending);
    assert_eq!(
        f.decide(&request.id, "reject", Some(&f.operator)).await,
        StatusCode::OK
    );
    assert_eq!(
        f.decide(&request.id, "approve", Some(&f.operator)).await,
        StatusCode::CONFLICT
    );
    assert_eq!(f.check(target()).await.status, ApprovalStatus::Rejected);
    let next = f
        .check(json!({"repo":REPO,"tag":"v1.2.4","commit_oid":HEAD,"pr":7}))
        .await;
    fs::remove_file(f.root.join("approval-operators.json")).unwrap();
    assert_eq!(f.list().await["approvals"][0]["web_enabled"], false);
    assert_eq!(
        f.decide(&next.id, "approve", Some(&f.operator)).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn expired_or_revoked_grants_are_never_spent() {
    let f = Fixture::new(policy("feishu")).await;
    for approved in [false, true] {
        let r = f.check(target()).await;
        if approved {
            f.approve(&r.id).await;
        }
        f.app
            .engine
            .lock()
            .unwrap()
            .state
            .approvals
            .get_mut(&r.id)
            .unwrap()
            .expires_at = Utc::now() - TimeDelta::seconds(1);
        assert_eq!(f.approvals().await[0].status, ApprovalStatus::Expired);
        assert_eq!(
            f.decide(&r.id, "approve", Some(&f.operator)).await,
            StatusCode::CONFLICT
        );
        let next = f.check(target()).await;
        assert_eq!(next.status, ApprovalStatus::Pending);
        assert_ne!(next.id, r.id);
        assert_eq!(f.saved().approvals[&r.id].status, ApprovalStatus::Expired);
    }
    let request = f.check(target()).await;
    f.approve(&request.id).await;
    f.app
        .config
        .lock()
        .unwrap()
        .release_risk_policies
        .get_mut("Acme/Widget")
        .unwrap()
        .authorized_reviewers
        .retain(|r| r != "web:alice");
    assert_eq!(f.check(target()).await.status, ApprovalStatus::Pending);
    assert_eq!(
        f.saved().approvals[&request.id].status,
        ApprovalStatus::Superseded
    );
}

#[tokio::test]
async fn path_rules_cover_renames_truncated_or_unavailable_evidence_and_allow_clean_paths() {
    let mut rules = policy("feishu");
    rules.protected_commands.clear();
    rules.protected_path_prefixes = vec!["signing/".into()];
    let f = Fixture::new(rules).await;
    let files = f.root.join("gh.files");
    assert!(f.push("waiting").await.contains("Incomplete"));
    for evidence in [
        json!([]),
        json!([{"filename":"docs/a"},{"filename":"docs/a"}]),
        json!([{"filename":"docs/a","status":"renamed"}]),
        json!([{}]),
    ] {
        fs::write(&files, evidence.to_string()).unwrap();
        assert!(f.push("waiting").await.contains("Incomplete"));
    }
    for evidence in [
        json!([{"filename":"signing/key.rs","status":"added"}]),
        json!([{"filename":"docs/key.rs","status":"renamed","previous_filename":"signing/key.rs"}]),
    ] {
        fs::write(&files, evidence.to_string()).unwrap();
        assert!(f.push("waiting").await.contains("signing/"));
    }
    assert_eq!(f.writes(), 0);
    fs::write(&files, r#"[{"filename":"docs/a","status":"modified"}]"#).unwrap();
    f.push("completed").await;
    assert_eq!(f.writes(), 1);
}

fn feishu_event(ts: u64, chat: &str, sender: &str, text: &str) -> Value {
    json!({
        "message_id": format!("message-{ts}"), "chat_id": chat, "create_time": ts.to_string(),
        "sender_id": sender, "sender_type":"user", "content":text, "msg_type":"text",
    })
}

fn dingtalk_message(text: &str) -> Value {
    json!({"messages":[{
        "openMessageId":"message", "openConversationId":"release", "senderOpenDingTalkId":"reviewer",
        "createTime":"2026-11-18 12:00:00", "sendType":"user", "text":text,
    }]})
}

#[tokio::test]
async fn unlisted_im_actor_cannot_approve() {
    let f = Fixture::new(policy("feishu")).await;
    let request = f.check(target()).await;
    let command = format!("approve {}", request.id);
    let mut runtime = f.runtime();
    let summary = runtime.tick(&Utc::now().to_rfc3339()).await.unwrap();
    assert_eq!(summary.delivered_outbox_messages, 1);
    let delivered = fs::read_to_string(f.root.join("lark.sent")).unwrap();
    for part in ["receive_id", "release", REPO, HEAD, TAG, &command] {
        assert!(delivered.contains(part), "{delivered}");
    }
    let state = f.saved();
    let notice = state.outbox.values().next().unwrap();
    assert_eq!(notice.purpose, OutboxPurpose::Attention);
    assert_eq!(notice.status, OutboxStatus::Sent);

    let mut bot = feishu_event(3, "release", "reviewer", &command);
    bot["sender_type"] = json!("app");
    let mut rich = feishu_event(4, "release", "reviewer", &command);
    rich["msg_type"] = json!("post");
    let events = [
        // This actor is on the general intake list, but is not a release reviewer.
        feishu_event(1, "release", "ordinary", &command),
        feishu_event(2, "general", "reviewer", &command),
        bot,
        rich,
        feishu_event(5, "release", "reviewer", &format!("[codex] {command}")),
        feishu_event(6, "release", "reviewer", &format!("{command} ")),
        feishu_event(7, "release", "reviewer", &format!("{command} please")),
    ];
    let events_path = f.root.join("lark.events");
    fs::write(
        &events_path,
        events
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    // Same actor ID in a different adapter is insufficient.
    fs::write(
        f.root.join("dws.messages"),
        dingtalk_message(&command).to_string(),
    )
    .unwrap();
    runtime
        .poll_sources(&mut RuntimeTickSummary::default(), &Utc::now().to_rfc3339())
        .await
        .unwrap();
    let state = f.saved();
    assert_eq!(state.approvals[&request.id].status, ApprovalStatus::Pending);
    assert!(state.triggers.is_empty() && state.effects.is_empty());

    fs::write(
        &events_path,
        feishu_event(8, "release", "reviewer", &command).to_string(),
    )
    .unwrap();
    runtime
        .poll_sources(&mut RuntimeTickSummary::default(), &Utc::now().to_rfc3339())
        .await
        .unwrap();
    let state = f.saved();
    assert_eq!(
        state.approvals[&request.id].decided_by.as_deref(),
        Some("feishu:reviewer")
    );
    assert_eq!(
        f.app
            .store
            .get_cursor("feishu-main", "latest_create_time_ms")
            .unwrap()
            .as_deref(),
        Some("8")
    );
    assert!(state.triggers.is_empty() && state.effects.is_empty());
    f.restart_engine();
    f.push("completed").await;
    assert_eq!(f.writes(), 1);
}

#[tokio::test]
async fn dingtalk_decision_is_checkpointed_without_trigger_fanout() {
    let mut im_only = policy("dingtalk");
    im_only
        .authorized_reviewers
        .retain(|r| r.starts_with("dingtalk:"));
    let f = Fixture::new(im_only).await;
    let request = f.check(target()).await;
    assert_eq!(f.list().await["approvals"][0]["web_enabled"], false);
    let mut runtime = f.runtime();
    runtime.tick(&Utc::now().to_rfc3339()).await.unwrap();
    let sent = fs::read_to_string(f.root.join("dws.sent")).unwrap();
    let command = format!("reject {}", request.id);
    assert!(sent.contains("release") && sent.contains(&command));
    fs::write(
        f.root.join("dws.messages"),
        dingtalk_message(&command).to_string(),
    )
    .unwrap();
    for _ in 0..2 {
        runtime.tick(&Utc::now().to_rfc3339()).await.unwrap();
    }
    let state = f.saved();
    let r = &state.approvals[&request.id];
    assert_eq!(r.status, ApprovalStatus::Rejected);
    assert_eq!(r.decided_by.as_deref(), Some("dingtalk:reviewer"));
    assert!(state.triggers.is_empty() && state.threads.is_empty() && state.effects.is_empty());
    assert!(
        f.app
            .store
            .get_cursor("dingtalk-main", "latest_create_time")
            .unwrap()
            .is_some()
    );
    f.push("waiting").await;
    assert_eq!(f.writes(), 0);
}

#[tokio::test]
async fn public_trigger_submission_cannot_forge_approval() {
    let f = Fixture::new(policy("feishu")).await;
    let request = f.check(target()).await;
    let command = format!("approve {}", request.id);
    let cfg = f.app.config.lock().unwrap().feishu.clone();
    let event = feishu_event(1, "release", "reviewer", &command);
    let (mut triggers, _) = parse_feishu_event_ndjson(&cfg, &event.to_string(), None);
    let mut trigger = triggers.pop().unwrap();
    trigger.addressed_agent = true;
    f.client
        .post(format!("{}/api/triggers", f.url))
        .json(&trigger)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(f.saved().triggers.contains_key(&trigger.id));
    f.client
        .post(format!("{}/api/chat/simulate", f.url))
        .json(&json!({"text": command}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(f.saved().approvals[&request.id], request);
    let mut forged = target();
    forged["status"] = json!("approved");
    let sop = format!("{}/api/sop/approvals", f.url);
    assert!(
        f.client
            .post(&sop)
            .json(&forged)
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    assert_eq!(
        f.client
            .post(&sop)
            .header("Origin", &f.url)
            .json(&target())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    f.push("waiting").await;
    assert_eq!(f.writes(), 0);
}

#[tokio::test]
async fn failed_sqlite_commit_never_publishes_a_decision_or_permits_a_write() {
    let f = Fixture::new(policy("feishu")).await;
    let request = f.check(target()).await;
    let db = rusqlite::Connection::open(f.root.join("nexus.db")).unwrap();
    let fail = "CREATE TRIGGER refuse BEFORE UPDATE ON engine_state BEGIN SELECT RAISE(ABORT, 'test rollback'); END;";
    db.execute_batch(fail).unwrap();
    assert_eq!(
        f.decide(&request.id, "approve", Some(&f.operator)).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(f.approvals().await, std::slice::from_ref(&request));
    let event = feishu_event(1, "release", "reviewer", &format!("approve {}", request.id));
    fs::write(f.root.join("lark.events"), event.to_string()).unwrap();
    assert!(
        f.runtime()
            .poll_sources(&mut RuntimeTickSummary::default(), &Utc::now().to_rfc3339())
            .await
            .is_err()
    );
    assert_eq!(f.approvals().await, std::slice::from_ref(&request));
    assert!(
        f.app
            .store
            .get_cursor("feishu-main", "latest_create_time_ms")
            .unwrap()
            .is_none()
    );
    db.execute_batch("DROP TRIGGER refuse;").unwrap();
    f.approve(&request.id).await;
    db.execute_batch(fail).unwrap();
    assert!(!f.run(&["--allow-tag"]).await.status.success());
    assert_eq!(f.writes(), 0);
    assert_eq!(f.approvals().await[0].status, ApprovalStatus::Approved);
    assert_eq!(
        f.saved().approvals[&request.id].status,
        ApprovalStatus::Approved
    );
}

#[tokio::test]
async fn only_opted_in_repositories_need_a_loopback_daemon() {
    let f = Fixture::new(policy("feishu")).await;
    let mut cfg = f.app.config.lock().unwrap().clone();
    cfg.http_addr = "192.0.2.1:3082".into();
    cfg.save().unwrap();
    let out = f.run(&["--allow-tag"]).await;
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("loopback"));
    assert_eq!(f.writes(), 0);
    cfg.release_risk_policies.clear();
    cfg.save().unwrap();
    f.push("completed").await;
    assert_eq!(f.writes(), 1);
    assert!(f.approvals().await.is_empty());
}

#[tokio::test]
async fn sop_endpoint_requires_a_loopback_peer_and_a_configured_target() {
    use axum::{body::Body, extract::connect_info::MockConnectInfo, http::Request};
    use tower::ServiceExt;
    let f = Fixture::new(policy("feishu")).await;
    let router = build_http_router(f.app.clone()).layer(MockConnectInfo(
        "192.0.2.1:3000".parse::<SocketAddr>().unwrap(),
    ));
    let request = Request::post("/api/sop/approvals")
        .header("Content-Type", "application/json")
        .header("X-Forwarded-For", "127.0.0.1")
        .body(Body::from(target().to_string()))
        .unwrap();
    assert_eq!(
        router.oneshot(request).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for (field, value) in [
        ("repo", json!("other/widget")),
        ("pr", json!(0)),
        ("commit_oid", json!("main")),
        ("tag", json!("v1.2")),
    ] {
        let mut body = target();
        body[field] = value;
        let response = f
            .client
            .post(format!("{}/api/sop/approvals", f.url))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_client_error());
    }
    assert!(f.approvals().await.is_empty());
}

#[tokio::test]
async fn invalid_policy_cannot_silently_disable_the_gate() {
    let f = Fixture::new(policy("feishu")).await;
    let cfg = f.app.config.lock().unwrap().clone();
    for (field, value) in [
        ("protected_commands", json!(["publish"])),
        ("protected_path_prefixes", json!(["../"])),
        ("authorized_reviewers", json!(["dingtalk:reviewer"])),
        ("authorized_reviewers", json!([])),
        ("ttl_minutes", json!(0)),
    ] {
        let mut invalid = serde_json::to_value(&cfg).unwrap();
        invalid["release_risk_policies"]["Acme/Widget"][field] = value;
        fs::write(f.root.join("config.json"), invalid.to_string()).unwrap();
        assert!(NexusConfig::load_or_default(&f.root).is_err());
    }
    let mut ambiguous = cfg;
    ambiguous
        .release_risk_policies
        .insert(REPO.into(), policy("dingtalk"));
    ambiguous.save().unwrap();
    assert!(NexusConfig::load_or_default(&f.root).is_err());
}

#[test]
fn older_snapshots_and_configs_default_to_no_approvals() {
    let mut state = serde_json::to_value(Engine::new("test").state).unwrap();
    state.as_object_mut().unwrap().remove("approvals");
    assert!(
        serde_json::from_value::<EngineState>(state)
            .unwrap()
            .approvals
            .is_empty()
    );
    let mut config =
        serde_json::to_value(NexusConfig::default_with_state_dir("test".into())).unwrap();
    config
        .as_object_mut()
        .unwrap()
        .remove("release_risk_policies");
    assert!(
        serde_json::from_value::<NexusConfig>(config)
            .unwrap()
            .release_risk_policies
            .is_empty()
    );
}
