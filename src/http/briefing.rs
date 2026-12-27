pub(super) mod visual;

use super::{AxumPath, Engine, Json, SharedAppState, State, StatusCode, write_failure};
use crate::core::briefing::{AnswerError, ReplyKind};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answer {
    revision: String,
    answer: String,
}

pub(super) async fn answer(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<Answer>,
) -> (StatusCode, Json<Value>) {
    confirm(&app, &id, &request, ReplyKind::Answer)
}

pub(super) async fn follow_up(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<Answer>,
) -> (StatusCode, Json<Value>) {
    confirm(&app, &id, &request, ReplyKind::FollowUp)
}

fn confirm(
    app: &SharedAppState,
    id: &str,
    request: &Answer,
    kind: ReplyKind,
) -> (StatusCode, Json<Value>) {
    let now = chrono::Utc::now().to_rfc3339();
    let mut engine = app.engine.lock().unwrap();
    let mut staged = Engine::from_state(engine.state.clone());
    match staged.reply_to_brief(id, &request.revision, kind, &request.answer, &now) {
        Err(error) => {
            let status = match error {
                AnswerError::NotFound => StatusCode::NOT_FOUND,
                AnswerError::Invalid => StatusCode::BAD_REQUEST,
                AnswerError::Stale => StatusCode::CONFLICT,
            };
            return (
                status,
                Json(json!({"ok": false, "error": error.to_string()})),
            );
        }
        Ok(true) => {
            if let Err(error) = app.store.save_engine_state(&staged.state, &now) {
                return write_failure("无法保存答复", error);
            }
            *engine = staged;
        }
        Ok(false) => {}
    }
    (
        StatusCode::OK,
        Json(json!({"ok": true, "ticket_id": id, "revision": request.revision})),
    )
}
