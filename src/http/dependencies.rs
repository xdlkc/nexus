//! Ticket dependency views, child creation, and atomic Web team dispatch.
use super::{AxumPath, Json, SharedAppState, State, StatusCode, write_failure};
use crate::config::NexusConfig;
use crate::core::dependencies::{ChildError, TeamDispatch, TeamDispatchRequest, TeamTask};
use crate::core::engine::Engine;
use crate::core::model::{ExecutionTarget, ReportStatus, TaskKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChildRequest {
    brief: String,
    #[serde(default, alias = "additional_prerequisite_ids")]
    prerequisite_ids: BTreeSet<String>,
    idempotency_key: String,
}

type Reply = (StatusCode, Json<Value>);

/// The dashboard previews the same allowlist used to resolve a new dispatch.
pub(super) fn team_presets(cfg: &NexusConfig) -> BTreeMap<&'static str, ExecutionTarget> {
    let mut presets = BTreeMap::from([
        ("quick_code", TaskKind::QuickCode.default_target()),
        ("deep_refactor", TaskKind::DeepRefactor.default_target()),
        ("hard_debug", TaskKind::HardDebug.default_target()),
    ]);
    if let Some(worker) = cfg.github_issue_worker() {
        presets.insert("issue_worker", worker.clone());
    }
    presets
}

pub(super) fn dispatch_repo(cfg: &NexusConfig, repo: &str) -> bool {
    cfg.github.repos.iter().any(|r| r == repo)
        && cfg
            .repositories
            .get(repo)
            .is_some_and(|p| !p.as_os_str().is_empty())
        && crate::sop::Github::new(cfg.github.gh_bin.clone(), repo.to_owned()).is_ok()
}

pub(super) async fn dispatch(
    State(app): State<SharedAppState>,
    payload: Result<Json<TeamDispatchRequest>, axum::extract::rejection::JsonRejection>,
) -> Reply {
    let error = |status, message: &str| (status, Json(json!({"ok": false, "error": message})));
    let receipt = |team: &TeamDispatch| {
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "request_id": team.request.request_id,
                "specialist_ids": team.specialist_ids,
                "integration_id": team.integration_id,
            })),
        )
    };
    let Ok(Json(mut request)) = payload else {
        return error(
            StatusCode::BAD_REQUEST,
            "请提交两项开发任务和一项集成验收任务",
        );
    };
    request.normalize();
    let key = request.request_id.clone();
    if key.is_empty() || key.len() > 256 {
        return error(StatusCode::BAD_REQUEST, "请提供有效的请求编号");
    }
    // Snapshot configuration without holding both locks. Replays are independent
    // of changes to watched repositories and configured worker targets.
    let (configured, presets) = {
        let cfg = app.config.lock().unwrap();
        (dispatch_repo(&cfg, &request.repo), team_presets(&cfg))
    };
    let mut engine = app.engine.lock().unwrap();
    if let Some(team) = engine.state.team_dispatches.get(&key) {
        return if team.request == request {
            receipt(team)
        } else {
            error(StatusCode::CONFLICT, "请求编号已用于另一份派发计划")
        };
    }
    if !configured {
        return error(
            StatusCode::BAD_REQUEST,
            "请选择已监听且已配置本地路径的 GitHub 仓库",
        );
    }
    let [first, second] = &request.specialists;
    let tasks = [first, second, &request.integration];
    if tasks.iter().any(|task| task.brief.is_empty()) {
        return error(StatusCode::BAD_REQUEST, "请填写全部三项任务");
    }
    let [Some(a), Some(b), Some(check)] =
        tasks.map(|task| presets.get(task.preset_id.as_str()).cloned())
    else {
        return error(StatusCode::BAD_REQUEST, "执行预设不可用，请刷新后重新选择");
    };
    let now = chrono::Utc::now().to_rfc3339();
    let mut staged = Engine::from_state(engine.state.clone());
    if let Err(err) = staged.stage_team_dispatch(request, [a, b, check], &now) {
        return reject(err);
    }
    if let Err(err) = app.store.save_engine_state(&staged.state, &now) {
        return write_failure("无法保存团队派发计划", err);
    }
    *engine = staged;
    receipt(&engine.state.team_dispatches[&key])
}

fn reject(error: ChildError) -> Reply {
    let status = match error {
        ChildError::NotFound(_) => StatusCode::NOT_FOUND,
        ChildError::Conflict => StatusCode::CONFLICT,
        ChildError::InvalidRequest | ChildError::RepositoryMismatch => StatusCode::BAD_REQUEST,
        ChildError::Acceptance(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (
        status,
        Json(json!({ "ok": false, "error": error.to_string() })),
    )
}

pub(super) async fn create(
    State(app): State<SharedAppState>,
    AxumPath(parent_id): AxumPath<String>,
    Json(request): Json<ChildRequest>,
) -> Reply {
    let now = chrono::Utc::now().to_rfc3339();
    // Publish the mandate, edge and pending launch together, only after SQLite commits.
    let mut engine = app.engine.lock().unwrap();
    let mut staged = Engine::from_state(engine.state.clone());
    let child_id = match staged.create_child_ticket(
        &parent_id,
        &request.brief,
        request.prerequisite_ids,
        &request.idempotency_key,
        &now,
    ) {
        Ok(id) => id,
        Err(error) => return reject(error),
    };
    if !engine.state.dependencies.contains_key(&child_id) {
        if let Err(error) = app.store.save_engine_state(&staged.state, &now) {
            return write_failure("无法保存子工单", error);
        }
        *engine = staged;
    }
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "child_id": child_id })),
    )
}

pub(super) async fn get(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Reply {
    let engine = app.engine.lock().unwrap();
    let state = &engine.state;
    let Some(ticket) = state.tickets.get(&id) else {
        return reject(ChildError::NotFound(id));
    };
    let repo = ticket.dependency_repo();
    // The overview may display an inferred default for tickets with no bound repository.
    let candidate_ids: Vec<_> = state
        .tickets
        .values()
        .filter(|t| t.id != id && repo.is_some() && t.dependency_repo() == repo)
        .map(|t| &t.id)
        .collect();
    let children: Vec<_> = state
        .dependencies
        .values()
        .filter(|edge| edge.prerequisite_ids.contains(&id))
        .filter_map(|edge| state.tickets.get(&edge.child_id))
        .map(|child| {
            json!({
                "ticket_id": child.id,
                "title": child.title,
                "progress": state.dependency_progress(&child.id),
            })
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "ticket_id": id,
            "repo": repo,
            "candidate_ids": candidate_ids,
            "progress": state.dependency_progress(&id),
            "prerequisites": state.prerequisites(&id).collect::<Vec<_>>(),
            "children": children,
        })),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum SamplePr {
    Open,
    Merged,
    Closed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rehearsal {
    first: SamplePr,
    second: SamplePr,
}

/// A disposable engine exercises the real merge gate. No SharedAppState, user
/// text, repository, adapter, clock, persistence or effect runner is involved.
pub(super) async fn rehearsal(
    axum::extract::Query(sample): axum::extract::Query<Rehearsal>,
) -> Result<Json<Value>, Reply> {
    let mut demo = Engine::new("rehearsal");
    let task = |name: &str| TeamTask {
        brief: name.into(),
        preset_id: "quick_code".into(),
    };
    let request = TeamDispatchRequest {
        repo: "sample/export".into(),
        request_id: "demo".into(),
        specialists: [task("A"), task("B")],
        integration: task("Integration"),
    };
    demo.stage_team_dispatch(
        request,
        std::array::from_fn(|_| TaskKind::QuickCode.default_target()),
        "demo",
    )
    .map_err(reject)?;
    let team = demo.state.team_dispatches["demo"].clone();
    for (i, status) in [sample.first, sample.second].into_iter().enumerate() {
        let key = format!("github:pr:sample/export#{}", i + 1);
        demo.record_worker_report(
            &team.specialist_ids[i],
            ReportStatus::Ready,
            "demo",
            None,
            Some(key.clone()),
            None,
            "demo",
        )
        .map_err(|e| reject(ChildError::Acceptance(e)))?;
        match status {
            SamplePr::Open => {}
            SamplePr::Merged => demo.thread_closed(&key, "merged", "demo"),
            SamplePr::Closed => demo.thread_closed(&key, "closed", "demo"),
        }
    }
    Ok(Json(
        json!({"progress": demo.state.dependency_progress(&team.integration_id)}),
    ))
}
