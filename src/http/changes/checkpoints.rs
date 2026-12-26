//! Ticket history lives outside the engine snapshot and spans assignment changes.

use super::{
    ApiError, AxumPath, Json, ReviewTarget, SharedAppState, State, StatusCode, Value, conflict,
    error, header, json, target, ticket,
};
use crate::core::model::AssignmentStatus;
use crate::workers::worktree::{WorktreeGuard, checkpoints::WorktreeCheckpoint};
use axum::{extract::Query, response::IntoResponse};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::timeout;

const KEEP: usize = 10;
const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(PartialEq, Eq)]
struct Current {
    target: ReviewTarget,
    can_save: bool,
    can_restore: bool,
}

fn current(app: &SharedAppState, id: &str) -> Result<Current, ApiError> {
    let engine = app.engine.lock().unwrap();
    let ticket = ticket(&engine, id)?;
    if ticket.github_issue().is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Only GitHub issues support checkpoints",
        ));
    }
    let target = target(app, ticket)?;
    let assignment = ticket.latest_assignment().expect("resolved assignment");
    let can_save = !assignment.interrupted_by_restart
        && !ticket.ended.as_ref().is_some_and(|end| end.by_person_stop)
        && assignment.status != AssignmentStatus::Running;
    Ok(Current {
        target,
        can_save,
        can_restore: can_save && assignment.status == AssignmentStatus::Ended,
    })
}

impl Current {
    fn reserve(&self, assignment_id: Option<&str>) -> Result<WorktreeGuard, ApiError> {
        if assignment_id.is_some_and(|id| id != self.target.assignment_id) {
            return Err(conflict("The assignment changed. Refresh and try again"));
        }
        if !self.can_save {
            return Err(conflict(
                "Cannot change checkpoints while running, stopped or interrupted",
            ));
        }
        WorktreeGuard::try_acquire(&self.target.dir)
            .ok_or_else(|| conflict("The worktree is in use"))
    }

    fn recheck(&self, app: &SharedAppState, id: &str) -> Result<(), ApiError> {
        if current(app, id)? != *self {
            return Err(conflict("The assignment changed. Refresh and try again"));
        }
        Ok(())
    }
}

fn storage_error() -> ApiError {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not access checkpoint history",
    )
}

fn history(app: &SharedAppState, id: &str) -> Result<Vec<WorktreeCheckpoint>, ApiError> {
    let Some(value) = app
        .store
        .get_setting(&format!("checkpoints/{id}"))
        .map_err(|_| storage_error())?
    else {
        return Ok(Vec::new());
    };
    let records: Vec<WorktreeCheckpoint> =
        serde_json::from_value(value).map_err(|_| storage_error())?;
    let engine = app.engine.lock().unwrap();
    let ticket = ticket(&engine, id)?;
    let latest = ticket
        .latest_assignment()
        .ok_or_else(|| conflict("No current assignment"))?;
    // A handoff keeps the worktree. Bind each saved ref to an assignment
    // that actually owned that worktree on this ticket.
    for saved in &records {
        if saved.ticket_id != ticket.id
            || !ticket.assignments.iter().any(|a| {
                a.id == saved.assignment_id
                    && a.ticket_id == ticket.id
                    && a.worktree_dir == latest.worktree_dir
            })
        {
            return Err(conflict(
                "Checkpoint does not belong to this ticket worktree",
            ));
        }
    }
    Ok(records)
}

fn find<'a>(
    records: &'a [WorktreeCheckpoint],
    id: &str,
) -> Result<&'a WorktreeCheckpoint, ApiError> {
    records.iter().find(|item| item.id == id).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            "Checkpoint not found for this ticket",
        )
    })
}

#[derive(Deserialize)]
pub(crate) struct View {
    // A saved checkpoint ID previews HEAD -> saved. "staged" shows HEAD -> index.
    compare: Option<String>,
}

pub(crate) async fn list(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Query(view): Query<View>,
) -> Result<impl IntoResponse, ApiError> {
    let source = current(&app, &id)?;
    let records = history(&app, &id)?;
    let (head, clean, comparison) = timeout(GIT_TIMEOUT, async {
        let (head, clean) = source.target.checkpoint_state().await.map_err(conflict)?;
        let comparison = if let Some(key) = view.compare.as_deref() {
            let saved = if key == "staged" {
                None
            } else {
                Some(find(&records, key)?)
            };
            Some(
                source
                    .target
                    .compare(&head, saved)
                    .await
                    .map_err(conflict)?,
            )
        } else {
            None
        };
        Ok::<_, ApiError>((head, clean, comparison))
    })
    .await
    .map_err(|_| conflict("Checkpoint comparison timed out"))??;
    source.recheck(&app, &id)?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "ok": true,
            "ticket_id": id,
            "assignment_id": source.target.assignment_id,
            "head_oid": head,
            "clean": clean,
            "can_save": source.can_save && clean,
            "can_restore": source.can_restore && clean,
            "checkpoints": records,
            "comparison": comparison,
        })),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    description: String,
    assignment_id: Option<String>,
    #[serde(alias = "expected_head_oid")]
    expected_head: Option<String>,
}

pub(crate) async fn create(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<Create>,
) -> Result<Json<Value>, ApiError> {
    let description = request.description.trim();
    if !(1..=200).contains(&description.chars().count()) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Expected a description of 1 to 200 characters",
        ));
    }
    let source = current(&app, &id)?;
    let guard = source.reserve(request.assignment_id.as_deref())?;
    let mut records = history(&app, &id)?;
    let head = timeout(
        GIT_TIMEOUT,
        source.target.clean_head(request.expected_head.as_deref()),
    )
    .await
    .map_err(|_| conflict("Checkpoint inspection timed out"))?
    .map_err(conflict)?;
    let now = chrono::Utc::now();
    let saved = WorktreeCheckpoint {
        id: format!(
            "cp-{}",
            now.timestamp_nanos_opt().ok_or_else(storage_error)?
        ),
        ticket_id: id.clone(),
        assignment_id: source.target.assignment_id.clone(),
        commit_oid: head,
        created_at: now.to_rfc3339(),
        description: description.to_owned(),
    };

    // Finish the ref/SQLite update even if the HTTP client disconnects.
    tokio::spawn(async move {
        let _guard = guard;
        source.recheck(&app, &id)?;
        let dir = &source.target.dir;
        saved.pin(dir).await.map_err(conflict)?;
        records.insert(0, saved.clone());
        let retained = &records[..records.len().min(KEEP)];
        if app
            .store
            .set_setting(
                &format!("checkpoints/{id}"),
                &json!(retained),
                &saved.created_at,
            )
            .is_err()
        {
            saved.unpin(dir).await;
            return Err(storage_error());
        }
        for expired in records.iter().skip(KEEP) {
            expired.unpin(dir).await;
        }
        Ok(Json(json!({ "ok": true, "checkpoint": saved })))
    })
    .await
    .map_err(|_| storage_error())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Restore {
    assignment_id: Option<String>,
    #[serde(alias = "expected_head_oid")]
    expected_head: String,
}

pub(crate) async fn restore(
    State(app): State<SharedAppState>,
    AxumPath((id, checkpoint_id)): AxumPath<(String, String)>,
    Json(request): Json<Restore>,
) -> Result<Json<Value>, ApiError> {
    let source = current(&app, &id)?;
    if !source.can_restore {
        return Err(conflict(
            "Restoration requires an idle, uninterrupted assignment",
        ));
    }
    let guard = source.reserve(request.assignment_id.as_deref())?;
    let records = history(&app, &id)?;
    let saved = find(&records, &checkpoint_id)?;
    let patch = timeout(
        GIT_TIMEOUT,
        source.target.check_restore(saved, &request.expected_head),
    )
    .await
    .map_err(|_| conflict("Restore validation timed out"))?
    .map_err(conflict)?;

    // Only the read/check phase is cancellable. Keep the reservation until
    // Git has finished writing both the worktree and the index.
    tokio::spawn(async move {
        let _guard = guard;
        source.recheck(&app, &id)?;
        patch.stage(&source.target.dir).await.map_err(conflict)?;
        Ok(Json(json!({
            "ok": true, "staged": true, "checkpoint_id": checkpoint_id, "head_oid": request.expected_head,
        })))
    })
    .await
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Could not confirm restore"))?
}
