//! Repository-scoped retest copy for the local console. No write path to the engine.
use super::{EngineState, Json, NexusConfig, Query, SharedAppState, State, StatusCode, header};
use crate::infra::retest::{Merge, Source, merged, render};
use crate::infra::store::SqliteStore;
use crate::infra::store::retest::{Edit, Format, Status};
use crate::workers::lessons::{ticket_repo, valid_repo};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(super) struct Index {
    repos: BTreeMap<String, Status>,
    targets: BTreeMap<String, Target>,
}

#[derive(Serialize)]
struct Target {
    repo: String,
    number: String,
}

// Build before the presentation-only overview inferences. Omit bodies and templates.
pub(super) fn index(
    store: &SqliteStore,
    config: &NexusConfig,
    state: &EngineState,
) -> anyhow::Result<Index> {
    let mut repos = store.retest_status()?;
    for repo in config
        .github
        .repos
        .iter()
        .filter(|r| valid_repo(r))
        .map(String::as_str)
        .chain(state.tickets.values().filter_map(ticket_repo))
    {
        repos.entry(repo.to_ascii_lowercase()).or_default();
    }
    // Ascending merge order keeps the latest PR per ticket on its card.
    let targets = merged(state)
        .into_iter()
        .map(|pr| {
            (
                pr.ticket.id.clone(),
                Target {
                    repo: pr.repo.to_ascii_lowercase(),
                    number: pr.number.to_string(),
                },
            )
        })
        .collect();
    Ok(Index { repos, targets })
}

type Error = (StatusCode, Json<Value>);

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"ok": false, "error": message})))
}

fn unavailable(_: anyhow::Error) -> Error {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "无法读写复测草稿，请稍后再试",
    )
}

fn validate(repo: &str) -> Result<(), Error> {
    if !valid_repo(repo) || repo != repo.to_ascii_lowercase() {
        return Err(error(StatusCode::BAD_REQUEST, "请选择有效仓库"));
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct Repository {
    repo: String,
}

pub(super) async fn list(
    State(app): State<SharedAppState>,
    Query(Repository { repo }): Query<Repository>,
) -> Result<impl IntoResponse, Error> {
    validate(&repo)?;
    let sources: Vec<_> = merged(&app.engine.lock().unwrap().state)
        .into_iter()
        .rev()
        .filter(|pr| pr.repo.eq_ignore_ascii_case(&repo))
        .map(Merge::source)
        .collect();
    let (format, drafts) = app.store.retest_book(&repo).map_err(unavailable)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "ok": true, "repo": repo, "format": format, "sources": sources, "drafts": drafts
        })),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SaveFormat {
    repo: String,
    format: Format,
}

pub(super) async fn save(
    State(app): State<SharedAppState>,
    Json(SaveFormat { repo, format }): Json<SaveFormat>,
) -> Result<Json<Value>, Error> {
    validate(&repo)?;
    if render(&format.pattern, &Source::default()).is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "格式最多 1200 字，需包含 1 到 12 个有效字段",
        ));
    }
    // Allow existing rules to be paused after the repository leaves the watch list.
    let configured = app
        .config
        .lock()
        .unwrap()
        .github
        .repos
        .iter()
        .any(|r| r.eq_ignore_ascii_case(&repo));
    if !configured
        && !app
            .engine
            .lock()
            .unwrap()
            .state
            .tickets
            .values()
            .any(|t| ticket_repo(t).is_some_and(|r| r.eq_ignore_ascii_case(&repo)))
        && !app
            .store
            .retest_status()
            .map_err(unavailable)?
            .contains_key(&repo)
    {
        return Err(error(StatusCode::NOT_FOUND, "此仓库未监听，也没有关联工单"));
    }
    let saved = app
        .store
        .save_retest_format(&repo, format)
        .map_err(unavailable)?
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "格式已在别处更新。请复制你的修改，重新打开后核对。",
            )
        })?;
    Ok(Json(json!({"ok": true, "repo": repo, "format": saved})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SaveDraft {
    repo: String,
    edit: Edit,
}

pub(super) async fn edit(
    State(app): State<SharedAppState>,
    Json(SaveDraft { repo, edit }): Json<SaveDraft>,
) -> Result<Json<Value>, Error> {
    validate(&repo)?;
    if edit.body.trim().is_empty() || edit.body.contains('\0') || edit.body.chars().count() > 6000 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "请填写 1 到 6000 字的复测稿",
        ));
    }
    let saved = app
        .store
        .edit_retest_draft(&repo, edit)
        .map_err(unavailable)?
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "这份草稿已变化。请复制你的修改，重新打开后核对。",
            )
        })?;
    Ok(Json(json!({"ok": true, "repo": repo, "edit": saved})))
}
