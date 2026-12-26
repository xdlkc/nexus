//! Ticket-scoped worktree review. Never use a client path as a Git argument.

pub(super) mod evidence;

use super::{AxumPath, Engine, Json, SharedAppState, State, StatusCode, header};
use crate::core::model::{DiffSnapshot, Ticket, TicketInput, TicketInputKind};
use crate::workers::worktree::review::ReviewTarget;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) mod checkpoints;

type ApiError = (StatusCode, Json<Value>);

fn error(status: StatusCode, message: &str) -> ApiError {
    (status, Json(json!({ "ok": false, "error": message })))
}

fn conflict(message: &str) -> ApiError {
    error(StatusCode::CONFLICT, message)
}

fn ticket<'a>(engine: &'a Engine, id: &str) -> Result<&'a Ticket, ApiError> {
    engine
        .state
        .tickets
        .get(id)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Ticket not found"))
}

fn target(app: &SharedAppState, ticket: &Ticket) -> Result<ReviewTarget, ApiError> {
    let assignment = ticket
        .latest_assignment()
        .filter(|assignment| assignment.ticket_id == ticket.id)
        .ok_or_else(|| conflict("No assignment to review"))?;
    let cfg = app.config.lock().unwrap();
    // Issue identity takes precedence, just as it does at worker launch.
    let repo = ticket
        .github_issue()
        .map(|(repo, _)| repo.to_owned())
        .or_else(|| ticket.repo.clone())
        .or_else(|| crate::runtime::infer_ticket_repo(ticket, &cfg));
    let checkout = repo
        .as_ref()
        .and_then(|repo| cfg.repositories.get(repo))
        .ok_or_else(|| conflict("No local checkout configured for this ticket"))?;
    Ok(ReviewTarget {
        assignment_id: assignment.id.clone(),
        branch: format!("agent/{}", ticket.short_name),
        checkout: checkout.clone(),
        dir: assignment.worktree_dir.clone().into(),
    })
}

pub(super) async fn diff(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let resolve = || {
        let engine = app.engine.lock().unwrap();
        target(&app, ticket(&engine, &id)?)
    };
    let current = resolve()?;
    let snapshot = current.snapshot().await.map_err(conflict)?;
    if resolve()? != current {
        return Err(conflict("The assignment changed during review"));
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(snapshot)))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rework {
    assignment_id: String,
    revision: String,
    request_id: String,
    #[serde(alias = "file")]
    path: String,
    #[serde(alias = "line")]
    new_line: usize,
    comment: String,
}

impl Rework {
    fn validate(&self) -> Result<(), ApiError> {
        let valid_id = (1..=128).contains(&self.request_id.len())
            && self
                .request_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c));
        if !valid_id || self.path.is_empty() || self.new_line == 0 {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Invalid review anchor or request ID",
            ));
        }
        if self.comment.is_empty() || self.comment.chars().count() > 4000 {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Expected a comment of 1 to 4000 characters",
            ));
        }
        Ok(())
    }

    fn matches_addition(&self, diff: &DiffSnapshot) -> bool {
        !diff.truncated
            && self.assignment_id == diff.assignment_id
            && self.revision == diff.revision
            && diff.files.iter().any(|file| {
                file.path == self.path
                    && !file.untracked
                    && !file.binary
                    && file
                        .hunks
                        .iter()
                        .flat_map(|hunk| &hunk.lines)
                        .any(|line| line.old_line.is_none() && line.new_line == Some(self.new_line))
            })
    }
}

pub(super) async fn rework(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut review): Json<Rework>,
) -> Result<Json<Value>, ApiError> {
    review.comment = review.comment.trim().to_owned();
    review.validate()?;

    let input_id = format!("review:{id}:{}", review.request_id);
    let kind = TicketInputKind::RouterNote {
        text: json!({
            "action": "Address this human code review in the same worktree and verify the change",
            "review": review,
        })
        .to_string(),
    };
    let accepted = || Json(json!({ "ok": true, "input_id": input_id }));

    // Check the durable input before the assignment: a successful first POST
    // can already have advanced the ticket by the time the response is retried.
    let resolve = |engine: &Engine| -> Result<Option<ReviewTarget>, ApiError> {
        let ticket = ticket(engine, &id)?;
        if let Some(input) = ticket.inputs.iter().find(|input| input.id == input_id) {
            return if input.kind == kind {
                Ok(None)
            } else {
                Err(conflict("Request ID already used for another review"))
            };
        }
        if ticket.github_issue().is_none() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "Only GitHub issues support rework",
            ));
        }
        if ticket.ended.as_ref().is_some_and(|end| end.by_person_stop)
            || ticket
                .latest_assignment()
                .is_some_and(|a| a.interrupted_by_restart)
        {
            return Err(conflict(
                "Cannot rework a stopped or interrupted assignment",
            ));
        }
        let current = target(&app, ticket)?;
        if current.assignment_id != review.assignment_id {
            return Err(conflict("The reviewed assignment has changed"));
        }
        Ok(Some(current))
    };

    let Some(current) = resolve(&app.engine.lock().unwrap())? else {
        return Ok(accepted());
    };
    // Git runs outside the engine mutex. Recheck ownership, stop state and
    // idempotency under the same lock that publishes the persisted update.
    let snapshot = current.snapshot().await;
    let mut engine = app.engine.lock().unwrap();
    let Some(latest) = resolve(&engine)? else {
        return Ok(accepted());
    };
    if latest != current || !review.matches_addition(&snapshot.map_err(conflict)?) {
        return Err(conflict(
            "Refresh the diff and select a current, complete addition",
        ));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let mut staged = Engine::from_state(engine.state.clone());
    let ticket = staged.state.tickets.get_mut(&id).expect("resolved ticket");
    ticket.inputs.push(TicketInput {
        id: input_id.clone(),
        kind,
        from_person: true,
        read_by_worker: false,
        handed_back_reason: None,
        at: now.clone(),
    });
    staged.resume_issue_for_unread_inputs(&id, &now);
    app.store
        .save_engine_state(&staged.state, &now)
        .map_err(|_| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not persist the review",
            )
        })?;
    engine.state = staged.state;
    Ok(accepted())
}
