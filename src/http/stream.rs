//! Assignment-scoped SSE over the append-only worker JSONL file.

use super::SharedAppState;
use crate::core::model::AssignmentStatus;
use crate::workers::driver::{WorkerTraceStep, observations::TraceDelta};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::unfold;
use serde::{Deserialize, Serialize};
use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, BufReader};

/// Enrich the legacy snapshot without changing its raw step fields. The UI
/// can keep the same badges and filters when replacing deltas on refresh.
#[derive(Serialize)]
pub(super) struct SnapshotStep {
    #[serde(flatten)]
    step: WorkerTraceStep,
    #[serde(skip_serializing_if = "Option::is_none")]
    delta: Option<TraceDelta>,
}

impl SnapshotStep {
    pub(super) fn recorded(cursor: u64, step: WorkerTraceStep) -> Self {
        let delta = TraceDelta::from_step(&step, cursor);
        Self { step, delta }
    }
}

impl From<WorkerTraceStep> for SnapshotStep {
    fn from(step: WorkerTraceStep) -> Self {
        Self { step, delta: None }
    }
}

#[derive(Deserialize)]
pub(super) struct StreamQuery {
    ticket_id: String,
    assignment_id: String,
    // EventSource cannot set a header on the initial request after a snapshot.
    cursor: Option<u64>,
}

impl StreamQuery {
    /// Read only the binding under the engine lock. A replaced assignment
    /// remains replayable, but it must never follow the new worker's log.
    fn end_reason(&self, app: &SharedAppState) -> Result<Option<&'static str>, StatusCode> {
        let engine = app.engine.lock().unwrap();
        let ticket = engine
            .state
            .tickets
            .get(&self.ticket_id)
            .ok_or(StatusCode::NOT_FOUND)?;
        let assignment = ticket
            .assignments
            .iter()
            .rev()
            .find(|a| a.id == self.assignment_id && a.ticket_id == self.ticket_id)
            .ok_or(StatusCode::NOT_FOUND)?;
        Ok(
            if ticket
                .latest_assignment()
                .is_some_and(|a| a.id != assignment.id)
            {
                Some("replaced")
            } else if !ticket.is_open() || assignment.status == AssignmentStatus::Ended {
                Some("ended")
            } else {
                None
            },
        )
    }
}

pub(super) async fn handle(
    State(app): State<SharedAppState>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if query.ticket_id.is_empty()
        || query.assignment_id.is_empty()
        || query.assignment_id.contains(['/', '\\'])
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let end = query.end_reason(&app)?;
    let cursor = match headers.get("last-event-id") {
        Some(id) => id
            .to_str()
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(StatusCode::BAD_REQUEST)?,
        None => query.cursor.unwrap_or(0),
    };
    let path = app
        .config
        .lock()
        .unwrap()
        .state_dir
        .join("traces")
        .join(format!("{}.jsonl", query.assignment_id));
    let mut tail = Tail {
        app,
        query,
        path,
        reader: None,
        cursor,
        line: Vec::new(),
        end,
        done: false,
    };
    tail.open()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if cursor > 0 {
        // Never interpret a suffix of a JSON record as an independent event.
        let invalid = StatusCode::RANGE_NOT_SATISFIABLE;
        let reader = tail.reader.as_mut().ok_or(invalid)?;
        reader
            .seek(SeekFrom::Start(cursor - 1))
            .await
            .map_err(|_| invalid)?;
        if reader.read_u8().await.map_err(|_| invalid)? != b'\n' {
            return Err(invalid);
        }
    }

    let events = unfold(tail, |mut tail| async move {
        let event = tail.next_event().await.transpose()?;
        Some((event, tail))
    });
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response())
}

struct Tail {
    app: SharedAppState,
    query: StreamQuery,
    path: PathBuf,
    reader: Option<BufReader<File>>,
    cursor: u64,
    line: Vec<u8>,
    end: Option<&'static str>,
    done: bool,
}

impl Tail {
    async fn open(&mut self) -> io::Result<()> {
        match File::open(&self.path).await {
            Ok(file) => self.reader = Some(BufReader::new(file)),
            // Pending assignments often have no file until the first tool turn.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    async fn next_event(&mut self) -> io::Result<Option<Event>> {
        while !self.done {
            if let Some(reader) = &mut self.reader
                && reader.read_until(b'\n', &mut self.line).await? > 0
                && self.line.ends_with(b"\n")
            {
                self.cursor += self.line.len() as u64;
                let record = serde_json::from_slice::<WorkerTraceStep>(&self.line);
                self.line.clear();
                if let Ok(step) = record
                    && step.assignment_id == self.query.assignment_id
                    && step.ticket_id == self.query.ticket_id
                    && let Some(delta) = TraceDelta::from_step(&step, self.cursor)
                {
                    let event = Event::default()
                        .id(self.cursor.to_string())
                        .json_data(delta)
                        .map_err(io::Error::other)?;
                    return Ok(Some(event));
                }
                continue;
            }

            // EOF, possibly in the middle of a UTF-8 character. Keep the
            // uncommitted bytes and read only the appended suffix next time.
            // A harness "error" may precede a fallback in this very same file.
            // Only the engine ends a subscription, after a final drain.
            if let Some(reason) = self.end {
                self.done = true;
                return Ok(Some(Event::default().event("end").data(reason)));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            self.end = self.query.end_reason(&self.app).unwrap_or(Some("replaced"));
            if self.reader.is_none() {
                self.open().await?;
            }
        }
        Ok(None)
    }
}
