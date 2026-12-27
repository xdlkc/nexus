//! Local `axum` Management Console & Worker-Callback HTTP API (`127.0.0.1:3082`).

mod approvals;
mod aside;
mod briefing;
mod changes;
mod config_validation;
mod dependencies;
mod lessons;
mod plans;
mod retest;
mod stream;

use crate::config::{AgentIdentityConfig, NexusConfig, ToolProbe, probe_environment};
use crate::core::engine::{Engine, EngineState};
use crate::core::gate::{evaluate_gate_strength, parse_inline_target_directive};
use crate::core::model::{
    AcceptMode, AdmissionStrength, AssignmentStatus, ChannelAddress, ExecutionTarget, HarnessKind,
    ReportStatus, SourceKindId, ThinkEffort, Trigger,
};
use crate::core::recall::RecallCaller;
use crate::infra::shims::provision_agent_workspace_from_config;
use crate::infra::store::SqliteStore;
use crate::router::jev::{JevTriageInput, preview_jev_triage};
use crate::router::jev_http::{HeuristicJevClassifier, HttpJevClient, HttpJevConfig};
use crate::router::orchestrator::RouterLlmConfig;
use crate::workers::driver::{
    WorkerTraceStep, extract_github_pr_reference, read_worker_trace_records,
};
use crate::workers::preflight::WorkspaceProfile;
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const DASHBOARD_HTML: &str = include_str!("dashboard.html");

mod budgets;
mod signals;

/// Shared daemon state accessible by the `axum` HTTP server and the background runtime loop.
#[derive(Clone)]
pub struct SharedAppState {
    pub engine: Arc<Mutex<Engine>>,
    pub store: Arc<SqliteStore>,
    pub config: Arc<Mutex<NexusConfig>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkerReportPayload {
    pub ticket_id: String,
    pub assignment_id: Option<String>,
    pub status: ReportStatus,
    pub summary: String,
    pub question: Option<String>,
    pub pull_request_thread_key: Option<String>,
    pub pull_request_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkerReadQuery {
    pub ticket_id: Option<String>,
    pub uri: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkerHandbackPayload {
    pub ticket_id: String,
    pub trigger_id: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkerSwitchTargetPayload {
    pub ticket_id: String,
    pub harness: HarnessKind,
    pub provider: String,
    pub model: String,
    pub think_effort: ThinkEffort,
    pub reason: String,
    pub git_status_diff: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AcceptModePayload {
    pub accept_mode: AcceptMode,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StopTicketPayload {
    pub ticket_id: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MemoryPayload {
    pub content: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SimulateChatPayload {
    pub text: String,
    #[serde(default)]
    pub thread_key: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateConfigPayload {
    pub bot_name: Option<String>,
    pub feishu_profile: Option<String>,
    pub github_bot_login: Option<String>,
    pub reply_in_thread: Option<bool>,
    pub ack_reaction: Option<String>,
    pub wake_keywords: Option<Vec<String>>,
    pub chat_ids: Option<Vec<String>>,
    pub dingtalk_chat_ids: Option<Vec<String>>,
    pub dingtalk_robot_code: Option<String>,
    pub github_repos: Option<Vec<String>>,
    pub workspace_profiles: Option<BTreeMap<String, WorkspaceProfile>>,
    pub default_repo: Option<String>,
    pub allowed_actors: Option<Vec<String>>,
    pub default_target: Option<ExecutionTarget>,
    pub jev_enabled: Option<bool>,
    pub jev: Option<HttpJevConfig>,
    pub router_llm: Option<RouterLlmConfig>,
    pub agent_identity: Option<AgentIdentityConfig>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TestJevPayload {
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkerTraceQuery {
    pub ticket_id: Option<String>,
    pub assignment_id: Option<String>,
}

/// Builds the `axum::Router` for the management console and worker-callback HTTP server.
pub fn build_http_router(state: SharedAppState) -> Router {
    Router::new()
        .route("/", get(handle_dashboard))
        .route("/assets/{*path}", get(handle_web_asset))
        .route("/api/overview", get(handle_get_overview))
        .route("/api/plans", get(plans::list).post(plans::create))
        .route("/api/plans/{id}", get(plans::read).post(plans::change))
        .route("/api/retest", get(retest::list))
        .route("/api/retest/format", post(retest::save))
        .route("/api/retest/draft", post(retest::edit))
        .route("/api/state", get(handle_get_state))
        .route("/api/tickets", get(handle_get_tickets))
        .route("/api/tickets/stop", post(handle_stop_ticket))
        .route("/api/tickets/{id}/answer", post(briefing::answer))
        .route("/api/tickets/{id}/aside", post(aside::ask))
        .route("/api/tickets/{id}/follow-up", post(briefing::follow_up))
        .route(
            "/api/tickets/{id}/visual-review",
            post(briefing::visual::submit),
        )
        .route("/api/tickets/{id}/diff", get(changes::diff))
        .route("/api/tickets/{id}/rework", post(changes::rework))
        .route(
            "/api/tickets/{id}/checkpoints",
            get(changes::checkpoints::list).post(changes::checkpoints::create),
        )
        .route(
            "/api/tickets/{id}/checkpoints/{checkpoint_id}/restore",
            post(changes::checkpoints::restore),
        )
        .route(
            "/api/tickets/{parent_id}/children",
            post(dependencies::create),
        )
        .route("/api/tickets/{id}/dependencies", get(dependencies::get))
        .route("/api/team-dispatches", post(dependencies::dispatch))
        .route(
            "/api/team-dispatches/rehearsal",
            get(dependencies::rehearsal),
        )
        .route("/api/tickets/{id}/evidence", get(changes::evidence::read))
        .route(
            "/api/tickets/{id}/evidence/refresh",
            post(changes::evidence::refresh),
        )
        .route("/api/triggers", post(handle_post_trigger))
        .route("/api/sop/issues", post(handle_sop_issue))
        .route("/api/sop/approvals", post(approvals::check))
        .route("/api/approvals", get(approvals::list))
        .route("/api/approvals/{id}/decide", post(approvals::decide))
        .route("/api/chat/simulate", post(handle_simulate_chat))
        .route("/api/jev/test", post(handle_test_jev))
        .route("/api/signals", get(signals::list))
        .route("/api/signals/{decision_id}/resolve", post(signals::resolve))
        .route("/api/identity/status", get(handle_identity_status))
        .route(
            "/api/config",
            get(handle_get_config).post(handle_update_config),
        )
        .route(
            "/api/memory",
            get(handle_get_memory).post(handle_save_memory),
        )
        .route("/api/memory/lessons", get(lessons::list))
        .route(
            "/api/memory/lessons/{fingerprint}/mute",
            post(lessons::mute),
        )
        .route("/api/worker/models", get(handle_worker_models))
        .route("/api/worker/report", post(handle_worker_report))
        .route("/api/worker/read", get(handle_worker_read))
        .route("/api/worker/trace", get(handle_get_worker_trace))
        .route("/api/worker/trace/stream", get(stream::handle))
        .route("/api/worker/handback", post(handle_worker_handback))
        .route(
            "/api/worker/switch-target",
            post(handle_worker_switch_target),
        )
        .route("/api/settings/accept-mode", post(handle_set_accept_mode))
        .route(
            "/api/settings/budgets",
            get(budgets::get).post(budgets::update),
        )
        .route("/api/budgets/usage", get(budgets::usage))
        .with_state(state)
}

async fn handle_worker_models() -> Json<serde_json::Value> {
    let (models, harnesses) = crate::workers::catalog::load_all_harness_catalogs().await;
    Json(serde_json::json!({
        "models": models,
        "harnesses": harnesses,
    }))
}

async fn handle_dashboard() -> Html<String> {
    let dist_index = std::path::Path::new("web/dist/index.html");
    if let Ok(content) = std::fs::read_to_string(dist_index) {
        return Html(content);
    }
    Html(DASHBOARD_HTML.to_owned())
}

async fn handle_web_asset(AxumPath(rel_path): AxumPath<String>) -> Response {
    if rel_path.contains("..") {
        return (StatusCode::BAD_REQUEST, "Invalid asset path").into_response();
    }
    let full_path = std::path::Path::new("web/dist/assets").join(&rel_path);
    let Ok(bytes) = std::fs::read(&full_path) else {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    };
    let mime = if rel_path.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if rel_path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if rel_path.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    };
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}

#[derive(Deserialize)]
struct OverviewQuery {
    // Default to the original response for API clients. Polling dashboards
    // opt out unless the user is actively inspecting the toolchain.
    toolchain: Option<bool>,
}

#[derive(Serialize)]
struct Overview {
    state: EngineState,
    briefing: BTreeMap<String, crate::core::briefing::BriefItem>,
    retest: Option<retest::Index>,
    plans: Option<crate::infra::store::plans::Digest>,
    config: NexusConfig,
    team_dispatch_presets: BTreeMap<&'static str, ExecutionTarget>,
    memory: String,
    toolchain: Vec<ToolProbe>,
}

async fn handle_get_overview(
    State(app): State<SharedAppState>,
    Query(query): Query<OverviewQuery>,
) -> Json<Overview> {
    let config = app.config.lock().unwrap().clone();
    // Infer presentation fields on a snapshot, never mutate live tickets on a GET.
    let mut state = app.engine.lock().unwrap().state.clone();
    let retest = retest::index(&app.store, &config, &state).ok();
    let briefing = state
        .tickets
        .values()
        .filter_map(|ticket| {
            let mut item = ticket.brief_item()?;
            item.can_follow_up &= ticket.mandate.policy_version == state.policy_version;
            item.can_annotate &= item.can_follow_up;
            Some((ticket.id.clone(), item))
        })
        .collect();
    for t in state.tickets.values_mut() {
        if t.repo.is_none() {
            t.repo = crate::runtime::infer_ticket_repo(t, &config);
        }
        if let Some(last_asg) = t.assignments.last_mut()
            && let Some(rep) = &mut last_asg.latest_report
            && rep.pull_request_url.is_none()
            && let Some((pr_key, pr_url)) = extract_github_pr_reference(&rep.summary)
        {
            rep.pull_request_url = Some(pr_url);
            if !t.follows.iter().any(|f| f.thread_key == pr_key) {
                t.follows.push(crate::core::model::FollowedThread {
                    thread_key: pr_key,
                    own: true,
                    closed: None,
                });
            }
        }
    }
    let memory = std::fs::read_to_string(config.state_dir.join("MEMORY.md")).unwrap_or_default();
    let toolchain = if query.toolchain.unwrap_or(true) {
        tokio::task::spawn_blocking(probe_environment)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Json(Overview {
        state,
        briefing,
        retest,
        plans: app.store.plan_digest().ok(),
        team_dispatch_presets: dependencies::team_presets(&config),
        config,
        memory,
        toolchain,
    })
}

async fn handle_get_state(State(app): State<SharedAppState>) -> Json<serde_json::Value> {
    let eng = app.engine.lock().unwrap();
    Json(serde_json::to_value(&eng.state).unwrap_or_default())
}

async fn handle_get_tickets(State(app): State<SharedAppState>) -> Json<serde_json::Value> {
    let eng = app.engine.lock().unwrap();
    let list: Vec<_> = eng.state.tickets.values().cloned().collect();
    Json(serde_json::json!({ "tickets": list }))
}

async fn handle_get_worker_trace(
    State(app): State<SharedAppState>,
    Query(query): Query<WorkerTraceQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    tokio::task::spawn_blocking(move || worker_trace_snapshot(app, query))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn worker_trace_snapshot(app: SharedAppState, query: WorkerTraceQuery) -> Json<serde_json::Value> {
    let state_dir = app.config.lock().unwrap().state_dir.clone();
    let eng = app.engine.lock().unwrap();

    let target_ticket = if let Some(tid) = &query.ticket_id {
        eng.state.tickets.get(tid).cloned()
    } else {
        eng.state
            .tickets
            .values()
            .max_by(|a, b| a.created_at.cmp(&b.created_at))
            .cloned()
    };

    let is_child = target_ticket
        .as_ref()
        .is_some_and(|ticket| eng.state.dependencies.contains_key(&ticket.id));
    drop(eng); // Trace files can be large. Never hold the engine while reading them.
    let Some(ticket) = target_ticket else {
        return Json(serde_json::json!({
            "ok": false,
            "steps": [],
        }));
    };

    let mut steps = Vec::new();
    let mut live = None;
    let historical_messages = std::cell::OnceCell::new();
    for asg in &ticket.assignments {
        if let Some(filter_asg) = &query.assignment_id
            && &asg.id != filter_asg
        {
            continue;
        }
        let disk_steps: Vec<_> = read_worker_trace_records(&state_dir, &asg.id)
            .filter(|(_, step)| step.ticket_id == ticket.id)
            .collect();
        if ticket.is_open()
            && asg.status != AssignmentStatus::Ended
            && ticket.latest_assignment().is_some_and(|a| a.id == asg.id)
        {
            live = Some(serde_json::json!({
                "assignment_id": asg.id,
                "cursor": disk_steps.last().map_or(0, |(cursor, _)| *cursor),
            }));
        }
        if !disk_steps.is_empty() {
            steps.extend(
                disk_steps
                    .into_iter()
                    .map(|(cursor, step)| stream::SnapshotStep::recorded(cursor, step)),
            );
        } else if !is_child || asg.latest_report.is_some() {
            // Reconstruct historical assignments without inventing a launch
            // for a child that is queued or was cancelled before starting.
            let mut push_historical = |step: WorkerTraceStep| steps.push(step.into());
            let mut seq = 1usize;
            let input_preview = ticket
                .inputs
                .iter()
                .map(|inp| format!("{:?}", inp.kind))
                .collect::<Vec<_>>()
                .join("\n");
            push_historical(WorkerTraceStep {
                seq,
                at: asg.started_at.clone(),
                assignment_id: asg.id.clone(),
                ticket_id: ticket.id.clone(),
                kind: "launch".to_owned(),
                title: format!(
                    "启动 Worker `{}` ({}:{}/{}:{})",
                    asg.id,
                    asg.target.harness.as_str(),
                    asg.target.provider,
                    asg.target.model,
                    asg.target.think_effort.as_str()
                ),
                detail: format!(
                    "Ticket: {} ({})\nWorktree: {}\nInputs:\n{}",
                    ticket.id, ticket.title, asg.worktree_dir, input_preview
                ),
            });

            let messages = historical_messages.get_or_init(|| {
                app.engine
                    .lock()
                    .unwrap()
                    .state
                    .outbox
                    .values()
                    .filter(|o| o.ticket_id.as_deref() == Some(&ticket.id))
                    .cloned()
                    .collect::<Vec<_>>()
            });
            for ob in messages {
                seq += 1;
                let is_thinking = ob.body.starts_with("💭");
                push_historical(WorkerTraceStep {
                    seq,
                    at: ob.created_at.clone(),
                    assignment_id: asg.id.clone(),
                    ticket_id: ticket.id.clone(),
                    kind: if is_thinking {
                        "thinking".to_owned()
                    } else {
                        "message".to_owned()
                    },
                    title: if is_thinking {
                        "实时思考播报 (Progress Note)".to_owned()
                    } else {
                        format!("Outbox 回复投递 ({}, {:?})", ob.id, ob.status)
                    },
                    detail: ob.body.clone(),
                });
            }

            if let Some(rep) = &asg.latest_report {
                seq += 1;
                push_historical(WorkerTraceStep {
                    seq,
                    at: rep.at.clone(),
                    assignment_id: asg.id.clone(),
                    ticket_id: ticket.id.clone(),
                    kind: if rep.status == ReportStatus::Failed {
                        "error".to_owned()
                    } else {
                        "finish".to_owned()
                    },
                    title: format!("Worker 执行完成 (status={:?})", rep.status),
                    detail: rep.summary.clone(),
                });
            }
        }
    }

    Json(serde_json::json!({
        "ok": true,
        "ticket_id": ticket.id,
        "title": ticket.title,
        "short_name": ticket.short_name,
        "assignments": ticket.assignments,
        "live": live,
        "steps": steps,
    }))
}

async fn handle_stop_ticket(
    State(app): State<SharedAppState>,
    Json(payload): Json<StopTicketPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let mut eng = app.engine.lock().unwrap();
    match eng.stop_ticket(&payload.ticket_id, &payload.reason, &now) {
        Ok(()) => {
            let _ = app.store.save_engine_state(&eng.state, &now);
            (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e })),
        ),
    }
}

async fn handle_get_config(State(app): State<SharedAppState>) -> Json<serde_json::Value> {
    let cfg = app.config.lock().unwrap();
    Json(serde_json::to_value(&*cfg).unwrap_or_default())
}

fn invalid_config_field(field: &str, error: &str) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "ok": false, "field": field, "error": error })),
    )
}

async fn handle_update_config(
    State(app): State<SharedAppState>,
    Json(payload): Json<UpdateConfigPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut current = app.config.lock().unwrap();
    let mut cfg = current.clone();
    let update_repo_bindings = payload.github_repos.is_some();
    if let Some(repos) = payload.github_repos {
        let Some(repos) = repos
            .iter()
            .map(|repo| config_validation::github_repo(repo).map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        else {
            return invalid_config_field(
                "github_repos",
                "每个仓库使用 owner/repo 或 GitHub 仓库网址，多个仓库用逗号分隔。",
            );
        };
        cfg.github.repos = repos;
    }
    if let Some(repo) = payload.default_repo {
        let repo = repo.trim();
        cfg.default_repo = if repo.is_empty() {
            None
        } else {
            let alias = config_validation::valid_repo_component(repo)
                && current.repositories.contains_key(repo);
            let Some(repo) = config_validation::github_repo(repo).or(alias.then_some(repo)) else {
                return invalid_config_field(
                    "default_repo",
                    "使用 owner/repo、GitHub 仓库网址或已配置的本地仓库别名。",
                );
            };
            Some(repo.to_owned())
        };
    }
    if let Some(name) = payload.bot_name
        && !name.is_empty()
    {
        cfg.feishu.bot_name = name;
    }
    if let Some(profile) = payload.feishu_profile {
        cfg.feishu.profile = if profile.trim().is_empty() {
            None
        } else {
            Some(profile.trim().to_owned())
        };
    }
    if let Some(gh_login) = payload.github_bot_login
        && !gh_login.trim().is_empty()
    {
        cfg.github.bot_login = gh_login.trim().to_owned();
    }
    if let Some(reply_in_thread) = payload.reply_in_thread {
        cfg.feishu.reply_in_thread = reply_in_thread;
    }
    if let Some(ack_reaction) = payload.ack_reaction {
        cfg.feishu.ack_reaction = if ack_reaction.trim().is_empty() {
            None
        } else {
            Some(ack_reaction.trim().to_owned())
        };
    }
    if let Some(wake) = payload.wake_keywords {
        cfg.feishu.wake_keywords = wake.clone();
        cfg.dingtalk.wake_keywords = wake;
    }
    if let Some(chats) = payload.chat_ids {
        cfg.feishu.chat_ids = chats;
    }
    if let Some(dt_chats) = payload.dingtalk_chat_ids {
        cfg.dingtalk.chat_ids = dt_chats;
    }
    if let Some(dt_robot) = payload.dingtalk_robot_code {
        cfg.dingtalk.robot_code = if dt_robot.trim().is_empty() {
            None
        } else {
            Some(dt_robot.trim().to_owned())
        };
    }
    if let Some(profiles) = payload.workspace_profiles {
        // Patch only the selected repositories so concurrent saves cannot
        // overwrite another repository's profile from a stale overview.
        cfg.workspace_profiles.extend(profiles);
        if cfg.validate_workspace_profiles().is_err() {
            return (
                StatusCode::BAD_REQUEST,
                Json(
                    serde_json::json!({"ok": false, "error": "工作区配置需要完整的 owner/repo 仓库名"}),
                ),
            );
        }
    }
    if let Some(actors) = payload.allowed_actors {
        cfg.allowed_actors = actors.into_iter().collect();
    }
    if let Some(target) = payload.default_target {
        for rule in &mut cfg.proactive_rules {
            rule.default_target = Some(target.clone());
        }
    }
    if let Some(enabled) = payload.jev_enabled {
        if enabled {
            if let Some(jcfg) = payload.jev {
                cfg.jev = Some(jcfg);
            }
        } else {
            cfg.jev = None;
        }
    } else if let Some(jcfg) = payload.jev {
        cfg.jev = Some(jcfg);
    }
    if let Some(rllm) = payload.router_llm {
        cfg.router_llm = rllm;
    }
    if let Some(mut aid) = payload.agent_identity {
        let email = aid.git_user_email.trim();
        if !config_validation::valid_email(email) {
            return invalid_config_field(
                "agent_identity.git_user_email",
                "请输入有效的 Git 提交邮箱，例如 name@example.com。",
            );
        }
        aid.git_user_email = email.to_owned();
        // If UI passes empty/masked token "***", preserve existing token unless explicitly cleared
        if aid.github_agent_token.as_deref() == Some("***") {
            aid.github_agent_token = cfg.agent_identity.github_agent_token.clone();
        } else if aid
            .github_agent_token
            .as_ref()
            .is_some_and(|s| s.trim().is_empty())
        {
            aid.github_agent_token = None;
        }
        cfg.agent_identity = aid;
    }
    if update_repo_bindings {
        cfg.sync_local_repositories();
    }
    if let Err(err) = cfg.save() {
        return write_failure("无法保存配置", err);
    }
    *current = cfg;
    if let Err(err) = provision_agent_workspace_from_config(&current) {
        return write_failure("配置已保存，工作空间更新失败", err);
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "config": &*current })),
    )
}

async fn handle_identity_status(State(app): State<SharedAppState>) -> Json<serde_json::Value> {
    let cfg = {
        let guard = app.config.lock().unwrap();
        let _ = provision_agent_workspace_from_config(&guard);
        guard.clone()
    };

    let abs_state_dir =
        std::fs::canonicalize(&cfg.state_dir).unwrap_or_else(|_| cfg.state_dir.clone());
    let worker_bin = abs_state_dir.join("worker-bin");
    let gitconfig_path = abs_state_dir.join("worker-gitconfig");
    let agent_home = abs_state_dir.join("agent-home");
    let gh_home = agent_home.join("gh");
    let gws_home = agent_home.join("gws");
    let dws_home = agent_home.join("dws");

    let home = std::env::var("HOME").unwrap_or_default();
    let clean_path = format!(
        "{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
    );

    // 1. Probe Host Git vs Nexus Isolated Git
    let host_git_name = tokio::process::Command::new("git")
        .env("PATH", &clean_path)
        .args(["config", "--global", "user.name"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let host_git_email = tokio::process::Command::new("git")
        .env("PATH", &clean_path)
        .args(["config", "--global", "user.email"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();

    let agent_git_name = tokio::process::Command::new("git")
        .env("PATH", &clean_path)
        .env("GIT_CONFIG_GLOBAL", &gitconfig_path)
        .args(["config", "--global", "user.name"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();
    let agent_git_email = tokio::process::Command::new("git")
        .env("PATH", &clean_path)
        .env("GIT_CONFIG_GLOBAL", &gitconfig_path)
        .args(["config", "--global", "user.email"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default();

    // 2. Probe Host `gh` vs Nexus `gh-agent`
    let host_gh_login = match tokio::process::Command::new("gh")
        .env("PATH", &clean_path)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_CONFIG_DIR")
        .args(["api", "user", "--jq", ".login"])
        .output()
        .await
    {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        _ => "未登录".to_owned(),
    };

    let gh_agent_bin = worker_bin.join("gh-agent");
    let (agent_gh_login, agent_gh_ok, agent_gh_note) =
        match tokio::process::Command::new(&gh_agent_bin)
            .args(["api", "user", "--jq", ".login"])
            .output()
            .await
        {
            Ok(out) if out.status.success() => {
                let login = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                (login, true, "已认证".to_owned())
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                (
                    "待登录 / 待配置 Token".to_owned(),
                    false,
                    if err.is_empty() {
                        "独立 GH_CONFIG_DIR 尚未登录".to_owned()
                    } else {
                        err.lines().next().unwrap_or("未认证").to_owned()
                    },
                )
            }
            Err(e) => ("不可用".to_owned(), false, e.to_string()),
        };

    let has_dedicated_gh_token = cfg
        .agent_identity
        .github_agent_token
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_isolated_gh_hosts = gh_home.join("hosts.yml").exists();
    let gh_is_isolated = !cfg.agent_identity.use_host_gh
        && (cfg.agent_identity.isolate_gh_config
            || has_dedicated_gh_token
            || has_isolated_gh_hosts);

    Json(serde_json::json!({
        "ok": true,
        "workspace": {
            "state_dir": abs_state_dir,
            "agent_home": agent_home,
            "worker_bin": worker_bin,
            "gitconfig_path": gitconfig_path,
            "gh_config_dir": gh_home,
            "gws_config_dir": gws_home,
            "dws_config_dir": dws_home,
        },
        "git": {
            "host_name": host_git_name,
            "host_email": host_git_email,
            "agent_name": agent_git_name,
            "agent_email": agent_git_email,
            "isolated": true,
        },
        "github": {
            "host_login": host_gh_login,
            "agent_login": agent_gh_login,
            "configured_bot_login": cfg.github.bot_login,
            "agent_authenticated": agent_gh_ok,
            "agent_note": agent_gh_note,
            "isolated": gh_is_isolated,
            "has_dedicated_token": has_dedicated_gh_token,
            "has_isolated_hosts_yml": has_isolated_gh_hosts,
            "login_cmd": format!("GH_CONFIG_DIR='{}' gh auth login", gh_home.display()),
        },
        "feishu": {
            "bot_name": cfg.feishu.bot_name,
            "bot_open_id": cfg.feishu.bot_open_id,
            "profile": cfg.feishu.profile,
            "isolated": cfg.feishu.profile.is_some(),
        },
        "gws": {
            "account": cfg.agent_identity.gws_account,
            "config_dir": gws_home,
            "isolated": true,
        },
        "dws": {
            "profile": cfg.agent_identity.dws_profile.or(cfg.dingtalk.profile),
            "robot_code": cfg.dingtalk.robot_code,
            "bot_open_id": cfg.dingtalk.bot_open_id,
            "chat_ids": cfg.dingtalk.chat_ids,
            "config_dir": dws_home,
            "isolated": true,
        }
    }))
}

async fn handle_get_memory(State(app): State<SharedAppState>) -> Json<serde_json::Value> {
    let path = app.config.lock().unwrap().state_dir.join("MEMORY.md");
    let content = std::fs::read_to_string(&path).unwrap_or_default();
    Json(serde_json::json!({
        "path": path,
        "content": content,
    }))
}

async fn handle_test_jev(
    State(app): State<SharedAppState>,
    Json(payload): Json<TestJevPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let (cleaned_text, inline_target) = parse_inline_target_directive(&payload.text);
    let (maybe_jcfg, rules, accept_mode, addressed) = {
        let cfg = app.config.lock().unwrap();
        let addr = crate::adapters::feishu::is_feishu_message_addressed(
            &cfg.feishu,
            "group",
            &cleaned_text,
            false,
        );
        (
            cfg.jev.clone(),
            cfg.proactive_rules.clone(),
            cfg.accept_mode,
            addr,
        )
    };

    let trig = Trigger {
        id: "test-trig-1".to_owned(),
        source_id: "feishu-main".to_owned(),
        source_kind: SourceKindId::Feishu,
        external_id: "test_1".to_owned(),
        thread_key: "test:thread:1".to_owned(),
        actor_id: "admin".to_owned(),
        actor_is_bot: false,
        addressed_agent: addressed,
        text: cleaned_text,
        reply_to_trigger_id: None,
        inline_target,
        reply_channel: None,
        at: chrono::Utc::now().to_rfc3339(),
        meta: BTreeMap::from([(
            crate::adapters::feishu::IMPLICIT_TASK_ELIGIBLE.to_owned(),
            true.into(),
        )]),
    };

    let triggers = vec![trig];
    let strength = if addressed {
        AdmissionStrength::Explicit
    } else {
        AdmissionStrength::Inferred
    };
    let input = JevTriageInput {
        triggers: &triggers,
        strength,
        accept_mode,
        thread_messages: &[],
        open_tickets: &[],
        rules: &rules,
    };
    let (mode_used, preview, fallback_reason) = match maybe_jcfg {
        Some(jcfg) if !jcfg.base_url.trim().is_empty() && !jcfg.api_key.trim().is_empty() => {
            match preview_jev_triage(&HttpJevClient::new(jcfg), &input).await {
                Ok(result) => ("remote-http-jev", Ok(result), None),
                Err(e) => (
                    "fallback-heuristic-jev",
                    preview_jev_triage(&HeuristicJevClassifier, &input).await,
                    Some(e.to_string()),
                ),
            }
        }
        _ => (
            "local-heuristic-jev",
            preview_jev_triage(&HeuristicJevClassifier, &input).await,
            None,
        ),
    };

    match preview {
        Ok((res, outcome)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "mode": mode_used,
                "addressed": addressed,
                "strength": strength,
                "result": res,
                "triage_outcome": match fallback_reason {
                    Some(reason) => format!("{outcome:?} (remote error: {reason})"),
                    None => format!("{outcome:?}"),
                },
            })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "ok": false,
                "mode": mode_used,
                "error": e.to_string(),
            })),
        ),
    }
}

async fn handle_save_memory(
    State(app): State<SharedAppState>,
    Json(payload): Json<MemoryPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let path = app.config.lock().unwrap().state_dir.join("MEMORY.md");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, &payload.content) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn handle_simulate_chat(
    State(app): State<SharedAppState>,
    Json(payload): Json<SimulateChatPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let ts_ms = chrono::Utc::now().timestamp_millis();
    let msg_id = format!("admin_{ts_ms}");
    let (cleaned_text, inline_target) = parse_inline_target_directive(&payload.text);

    let (source_id, chat_id, actor_id, policy) = {
        let cfg = app.config.lock().unwrap();
        let cid = cfg
            .feishu
            .chat_ids
            .first()
            .cloned()
            .unwrap_or_else(|| "admin_console".to_owned());
        let aid = cfg
            .allowed_actors
            .iter()
            .next()
            .cloned()
            .unwrap_or_else(|| "admin".to_owned());
        (
            cfg.feishu.source_id.clone(),
            cid,
            aid,
            cfg.admission_policy(),
        )
    };

    let reply_channel = if chat_id != "admin_console" {
        Some(ChannelAddress::FeishuTopic {
            source_id: source_id.clone(),
            chat_id: chat_id.clone(),
            root_message_id: msg_id.clone(),
            reply_to_message_id: msg_id.clone(),
        })
    } else {
        None
    };

    let thread_key = payload
        .thread_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            match payload
                .repo
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(repo) => format!("web:repo:{repo}:{msg_id}"),
                None => format!("admin:chat:{chat_id}:{msg_id}"),
            }
        });

    let trigger = Trigger {
        id: format!("admin-trig-{ts_ms}"),
        source_id,
        source_kind: SourceKindId::Feishu,
        external_id: msg_id.clone(),
        thread_key,
        actor_id: actor_id.clone(),
        actor_is_bot: false,
        addressed_agent: true,
        text: cleaned_text,
        reply_to_trigger_id: None,
        inline_target,
        reply_channel,
        at: now.clone(),
        meta: BTreeMap::new(),
    };

    let mut eng = app.engine.lock().unwrap();
    let accept_mode = eng.state.accept_mode.unwrap_or(AcceptMode::Auto);
    let strength = evaluate_gate_strength(&actor_id, false, true, &policy, accept_mode);
    let disp = eng.receive_trigger(trigger, strength);
    let _ = app.store.save_engine_state(&eng.state, &now);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "disposition": format!("{disp:?}"),
        })),
    )
}

async fn handle_post_trigger(
    State(app): State<SharedAppState>,
    Json(trigger): Json<Trigger>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let policy = app.config.lock().unwrap().admission_policy();
    let mut eng = app.engine.lock().unwrap();
    let accept_mode = eng.state.accept_mode.unwrap_or(AcceptMode::Auto);
    let is_subscribed_thread = eng
        .state
        .threads
        .get(&trigger.thread_key)
        .is_some_and(|t| !t.subscribed_tickets.is_empty());
    let mut strength = evaluate_gate_strength(
        &trigger.actor_id,
        trigger.actor_is_bot,
        trigger.addressed_agent || is_subscribed_thread,
        &policy,
        accept_mode,
    );
    if is_subscribed_thread && !trigger.actor_is_bot && strength == AdmissionStrength::NotAdmitted {
        strength = AdmissionStrength::Explicit;
    }
    let disp = eng.receive_trigger(trigger, strength);
    let _ = app.store.save_engine_state(&eng.state, &now);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "strength": strength,
            "disposition": format!("{disp:?}"),
        })),
    )
}

#[derive(Deserialize)]
struct SopIssuePayload {
    repo: String,
    number: u64,
    #[serde(default)]
    start: bool,
}

async fn handle_sop_issue(
    State(app): State<SharedAppState>,
    Json(payload): Json<SopIssuePayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    use crate::core::model::{AssignmentStatus, TaskKind};
    let reject = |status, error: &str| (status, Json(serde_json::json!({"ok": false, "error": error})));
    if payload.number == 0
        || crate::sop::Github::new("gh".into(), payload.repo.clone()).is_err()
    {
        return reject(StatusCode::BAD_REQUEST, "Expected a GitHub owner/name and an issue number");
    }
    let (checkout_exists, target) = {
        let cfg = app.config.lock().unwrap();
        (
            cfg.repositories.get(&payload.repo).is_some_and(|path| path.join(".git").exists()),
            cfg.github_issue_worker().cloned()
                .unwrap_or_else(|| TaskKind::QuickCode.default_target()),
        )
    };
    let thread = format!("github:issue:{}#{}", payload.repo, payload.number);
    let mut engine = app.engine.lock().unwrap();
    if let Some(ticket) = engine.state.tickets.values().find(|ticket| ticket.origin_thread_key == thread) {
        let prefix = format!("github:pr:{}#", payload.repo);
        let owned_prs: Vec<u64> = ticket.follows.iter()
            .filter(|follow| follow.own)
            .filter_map(|follow| follow.thread_key.strip_prefix(&prefix)?.parse().ok())
            .collect();
        if owned_prs.len() > 1 {
            return reject(StatusCode::CONFLICT, "More than one PR is linked; pass --pr explicitly");
        }
        return (StatusCode::OK, Json(serde_json::json!({
            "ok": true, "ticket_id": ticket.id, "pr_number": owned_prs.first(),
            "waiting": ticket.latest_assignment().is_some_and(|assignment| {
                matches!(assignment.status, AssignmentStatus::Pending | AssignmentStatus::Running)
            }),
        })));
    }
    if !payload.start {
        return reject(StatusCode::NOT_FOUND, "No Nexus ticket for this issue; pass --pr or run deliver-pr");
    }
    if !checkout_exists {
        return reject(StatusCode::CONFLICT, "Configure the repository's local checkout before delivering a PR");
    }
    let trigger = engine.state.threads.get(&thread)
        .and_then(|thread| thread.queued_trigger_ids.iter().rev()
            .filter_map(|id| engine.state.triggers.get(id))
            .find(|trigger| trigger.source_kind == SourceKindId::Github && !trigger.actor_is_bot))
        .map(|trigger| (trigger.id.clone(), trigger.text.lines().next().unwrap_or("Issue").to_owned()));
    let Some((trigger_id, title)) = trigger else {
        return reject(StatusCode::CONFLICT, "No pending issue input; ensure the repository is watched and polled");
    };
    let now = chrono::Utc::now().to_rfc3339();
    let mut staged = Engine::from_state(engine.state.clone());
    let ticket = match staged.accept_ticket(
        &trigger_id, title, Some(payload.repo), AdmissionStrength::Explicit, vec![],
        target, Some("已接单，开始复现和验证。"), &now,
    ) {
        Ok(ticket) => ticket,
        Err(error) => return reject(StatusCode::CONFLICT, &error),
    };
    staged.state.effects.retain(|effect| !matches!(&effect.kind,
        crate::core::model::EffectKind::RunEval { thread_key, .. } if thread_key == &thread));
    if app.store.save_engine_state(&staged.state, &now).is_err() {
        return reject(StatusCode::INTERNAL_SERVER_ERROR, "Could not persist the issue ticket");
    }
    engine.state = staged.state;
    (StatusCode::ACCEPTED, Json(serde_json::json!({"ok": true, "ticket_id": ticket, "waiting": true})))
}

async fn handle_worker_report(
    State(app): State<SharedAppState>,
    Json(payload): Json<WorkerReportPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let memory_config =
        (payload.status == ReportStatus::Ready).then(|| app.config.lock().unwrap().clone());
    let mut eng = app.engine.lock().unwrap();
    if let Some(ticket) = eng.state.tickets.get_mut(&payload.ticket_id)
        && ticket.github_issue().is_some()
    {
        let current = ticket
            .is_open()
            .then(|| ticket.latest_assignment_mut())
            .flatten();
        let Some(assignment) = current.filter(|assignment| {
            assignment.status == crate::core::model::AssignmentStatus::Running
                && payload.assignment_id.as_deref() == Some(assignment.id.as_str())
        }) else {
            return (
                StatusCode::CONFLICT,
                Json(
                    serde_json::json!({ "ok": false, "error": "Report does not match the running assignment" }),
                ),
            );
        };
        if payload.status != ReportStatus::Progress {
            assignment.pending_report = Some(crate::core::model::AssignmentReport {
                status: payload.status,
                summary: payload.summary,
                question: payload.question,
                pull_request_url: payload.pull_request_url,
                at: now.clone(),
            });
            let _ = app.store.save_engine_state(&eng.state, &now);
            return (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "pending_verification": true })),
            );
        }
    }
    match eng.record_worker_report(
        &payload.ticket_id,
        payload.status,
        payload.summary,
        payload.question,
        payload.pull_request_thread_key,
        payload.pull_request_url,
        &now,
    ) {
        Ok(()) => {
            let _ = app.store.save_engine_state(&eng.state, &now);
            if let Some(config) = memory_config {
                crate::runtime::consolidate_memory_file(&config, &eng.state);
            }
            (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e })),
        ),
    }
}

async fn handle_worker_read(
    State(app): State<SharedAppState>,
    Query(query): Query<WorkerReadQuery>,
) -> (StatusCode, Json<serde_json::Value>) {
    let eng = app.engine.lock().unwrap();
    let caller = match query.ticket_id {
        Some(tid) if !tid.is_empty() => RecallCaller::Worker { ticket_id: tid },
        _ => RecallCaller::MainRouter,
    };
    match eng.read_recall_resource(&caller, &query.uri) {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(e) => (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": e })),
        ),
    }
}

async fn handle_worker_handback(
    State(app): State<SharedAppState>,
    Json(payload): Json<WorkerHandbackPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let mut eng = app.engine.lock().unwrap();
    match eng.handback_trigger(
        &payload.ticket_id,
        &payload.trigger_id,
        &payload.reason,
        &now,
    ) {
        Ok(handed_back) => {
            let _ = app.store.save_engine_state(&eng.state, &now);
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "handed_back": handed_back })),
            )
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e })),
        ),
    }
}

async fn handle_worker_switch_target(
    State(app): State<SharedAppState>,
    Json(payload): Json<WorkerSwitchTargetPayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let mut eng = app.engine.lock().unwrap();
    let target = ExecutionTarget {
        harness: payload.harness,
        provider: payload.provider,
        model: payload.model,
        think_effort: payload.think_effort,
    };
    match eng.switch_execution_target(
        &payload.ticket_id,
        target,
        &payload.reason,
        payload.git_status_diff.as_deref().unwrap_or(""),
        &now,
    ) {
        Ok(assignment_id) => {
            let _ = app.store.save_engine_state(&eng.state, &now);
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "assignment_id": assignment_id })),
            )
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": e })),
        ),
    }
}

fn write_failure(
    operation: &str,
    err: impl std::fmt::Display,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "ok": false, "error": format!("{operation}。{err}") })),
    )
}

async fn handle_set_accept_mode(
    State(app): State<SharedAppState>,
    Json(payload): Json<AcceptModePayload>,
) -> (StatusCode, Json<serde_json::Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    {
        let mut current = app.config.lock().unwrap();
        let mut cfg = current.clone();
        cfg.accept_mode = payload.accept_mode;
        if let Err(err) = cfg.save() {
            return write_failure("无法保存准入模式", err);
        }
        *current = cfg;
    }
    let mut eng = app.engine.lock().unwrap();
    eng.state.accept_mode = Some(payload.accept_mode);
    if let Err(err) = app.store.save_engine_state(&eng.state, &now).and_then(|_| {
        app.store.set_setting("accept_mode", &serde_json::json!(payload.accept_mode), &now)
    }) {
        return write_failure("准入模式已应用，但未能写入数据库", err);
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "accept_mode": payload.accept_mode })),
    )
}

#[cfg(test)]
mod tests;
