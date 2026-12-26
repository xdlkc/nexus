//! Repository-scoped lesson listing and visibility controls.
use super::{AxumPath, Json, Query, SharedAppState, State, StatusCode, header};
use crate::workers::lessons;
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::{Value, json};

type Error = (StatusCode, Json<Value>);

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"ok": false, "error": message})))
}

#[derive(Deserialize)]
pub(super) struct Repository {
    repo: String,
}

pub(super) async fn list(
    State(app): State<SharedAppState>,
    Query(Repository { repo }): Query<Repository>,
) -> Result<impl IntoResponse, Error> {
    if !lessons::valid_repo(&repo) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "请选择完整的 owner/repo 仓库名",
        ));
    }
    let items = lessons::list(&app.store, &repo)
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "无法读取仓库经验"))?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok": true, "repo": repo, "lessons": items})),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MuteRequest {
    repo: Option<String>,
    muted: Option<bool>,
}

pub(super) async fn mute(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<MuteRequest>>,
) -> Result<Json<Value>, Error> {
    let missing = || error(StatusCode::NOT_FOUND, "未找到该仓库的经验");
    let repo = lessons::fingerprint_repo(&id).ok_or_else(missing)?;
    let muted = match body {
        Some(Json(request)) => {
            if request.repo.as_ref().is_some_and(|r| *r != repo) {
                return Err(missing());
            }
            request.muted.unwrap_or(true)
        }
        None => true,
    };
    let lesson = lessons::set_muted(&app.store, &repo, &id, muted)
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "无法保存仓库经验设置"))?
        .ok_or_else(missing)?;
    Ok(Json(json!({"ok": true, "lesson": lesson})))
}
