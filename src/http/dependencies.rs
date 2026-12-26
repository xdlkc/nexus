//! Ticket dependency views and explicit Web workspace child creation.
use super::{AxumPath, Json, SharedAppState, State, StatusCode, write_failure};
use crate::core::dependencies::ChildError;
use crate::core::engine::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChildRequest {
    brief: String,
    #[serde(default, alias = "additional_prerequisite_ids")]
    prerequisite_ids: BTreeSet<String>,
    idempotency_key: String,
}

type Reply = (StatusCode, Json<Value>);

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
