//! Local-console plans. Saving and editing cannot queue work.
use super::{AxumPath, Engine, Json, SharedAppState, State, StatusCode, dependencies, header};
use crate::core::plans::{Change, Create, Plan};
use axum::{extract::rejection::JsonRejection, response::IntoResponse};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Error = (StatusCode, Json<Value>);
type Body<T> = Result<Json<T>, JsonRejection>;

fn failure(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"ok":false, "error":message})))
}

fn bad(message: &str) -> Error {
    failure(StatusCode::BAD_REQUEST, message)
}

fn conflict() -> Error {
    failure(
        StatusCode::CONFLICT,
        "这份托付已变化。可复制修改，再重新打开核对。",
    )
}

fn unavailable(_: anyhow::Error) -> Error {
    failure(StatusCode::INTERNAL_SERVER_ERROR, "无法读写托付，请重试")
}

fn response(plan: Plan) -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok":true,"plan":plan})),
    )
}

// Bind retries to the complete typed request, including the previous revision.
fn fingerprint(value: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(value).expect("serializable plan request");
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn load(app: &SharedAppState, id: &str) -> Result<(Plan, String), Error> {
    app.store
        .load_plan(id)
        .map_err(unavailable)?
        .ok_or_else(|| failure(StatusCode::NOT_FOUND, "找不到这份托付"))
}

pub(super) async fn list(State(app): State<SharedAppState>) -> Result<impl IntoResponse, Error> {
    let plans = app.store.plan_summaries().map_err(unavailable)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok":true, "plans":plans})),
    ))
}

pub(super) async fn read(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, Error> {
    Ok(response(load(&app, &id)?.0))
}

pub(super) async fn create(
    State(app): State<SharedAppState>,
    payload: Body<Create>,
) -> Result<impl IntoResponse, Error> {
    let Json(request) = payload.map_err(|_| bad("请提交完整的托付"))?;
    let hash = fingerprint(&request);
    let plan = Plan::create(request, &chrono::Utc::now().to_rfc3339())
        .ok_or_else(|| bad("请核对托付名称、原话、日期和 2 到 8 件事项"))?;
    if !app
        .store
        .save_plan(&plan, &hash, None)
        .map_err(unavailable)?
    {
        let (current, prior) = load(&app, &plan.id)?;
        return if prior == hash {
            Ok(response(current))
        } else {
            Err(conflict())
        };
    }
    Ok(response(plan))
}

pub(super) async fn change(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    payload: Body<Change>,
) -> Result<impl IntoResponse, Error> {
    let Json(change) = payload.map_err(|_| bad("请核对事项和版本"))?;
    let hash = fingerprint(&change);
    // Serialize dispatch retries before reading the plan. Otherwise a concurrent
    // retry can see the first request's new triggers but its pre-dispatch plan.
    let mut live = matches!(change, Change::Dispatch { .. }).then(|| app.engine.lock().unwrap());
    let (mut plan, prior) = load(&app, &id)?;
    if hash == prior {
        return Ok(response(plan));
    }
    if change.revision() != plan.revision {
        return Err(conflict());
    }
    if plan.archived && matches!(change, Change::Edit { .. } | Change::Dispatch { .. }) {
        return Err(bad("请先恢复托付，再修改或派发事项"));
    }
    plan.revision += 1;
    let now = chrono::Utc::now().to_rfc3339();
    plan.updated_at = now.clone();
    let staged = match change {
        Change::Rename { title, .. } => {
            plan.rename(&title).map_err(bad)?;
            None
        }
        Change::Archive { archived, .. } => {
            if archived == plan.archived {
                return Err(bad("归档状态没有变化"));
            }
            plan.archived = archived;
            None
        }
        Change::Edit { index, entry, .. } => {
            plan.edit(index, entry).map_err(bad)?;
            None
        }
        Change::Dispatch {
            repo,
            preset_id,
            target,
            items,
            ..
        } => {
            let engine = live.as_deref_mut().expect("dispatch holds the engine lock");
            let resolved = {
                let cfg = app.config.lock().unwrap();
                if !dependencies::dispatch_repo(&cfg, &repo) {
                    return Err(bad("请选择已监听且已配置本地路径的 GitHub 仓库"));
                }
                dependencies::team_presets(&cfg).remove(preset_id.as_str())
            };
            let Some(resolved) = resolved.filter(|current| *current == target) else {
                return Err(failure(StatusCode::CONFLICT, "执行预设已变化，请重新预览"));
            };
            let mut staged = Engine::from_state(engine.state.clone());
            plan.dispatch(&mut staged, repo, resolved, &items, &now)
                .map_err(bad)?;
            Some(staged)
        }
    };
    let saved = app
        .store
        .save_plan(&plan, &hash, staged.as_ref().map(|e| &e.state))
        .map_err(unavailable)?;
    if !saved {
        // Another window may have completed this exact change after our read.
        let (current, prior) = load(&app, &id)?;
        return if prior == hash {
            Ok(response(current))
        } else {
            Err(conflict())
        };
    }
    if let (Some(mut engine), Some(staged)) = (live, staged) {
        *engine = staged;
    }
    Ok(response(plan))
}
