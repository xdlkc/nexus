//! Keep quotes, evidence and contact history out of the polling snapshot.
use super::SqliteStore;
use crate::core::{
    engine::EngineState,
    feedback::{Feedback, Stage},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub(super) fn initialize(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS feedback (
            id TEXT PRIMARY KEY, revision INTEGER NOT NULL, stage TEXT NOT NULL,
            updated_at TEXT NOT NULL, last_change TEXT NOT NULL, body TEXT NOT NULL
        );",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Digest {
    revision: i64,
    pending: i64,
}

#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    revision: u32,
    origin: String,
    ticket_id: Option<String>,
    excerpt: String,
    stage: String,
}

impl SqliteStore {
    pub(crate) fn feedback_digest(&self) -> anyhow::Result<Digest> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(conn.query_row(
            "SELECT coalesce(sum(revision),0), count(*) FILTER (WHERE stage!='resolved') FROM feedback",
            [],
            |row| Ok(Digest { revision: row.get(0)?, pending: row.get(1)? }),
        )?)
    }

    pub(crate) fn feedback_list(&self) -> anyhow::Result<Vec<Summary>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut stmt = conn.prepare(
            "SELECT id, revision, stage, json_extract(body,'$.report.origin'),
                    json_extract(body,'$.report.ticket_id'), substr(json_extract(body,'$.report.quote'),1,48)
             FROM feedback ORDER BY stage='resolved', updated_at DESC, id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Summary {
                id: row.get(0)?,
                revision: row.get(1)?,
                stage: row.get(2)?,
                origin: row.get(3)?,
                ticket_id: row.get(4)?,
                excerpt: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn feedback(&self, id: &str) -> anyhow::Result<Option<(Feedback, String)>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT body, last_change FROM feedback WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(body, change)| Ok((serde_json::from_str(&body)?, change)))
            .transpose()
    }

    // The follow-up and the recorded handoff must either both survive a restart or neither.
    pub(crate) fn save_feedback(
        &self,
        item: &Feedback,
        change: &str,
        engine: Option<&EngineState>,
    ) -> anyhow::Result<bool> {
        let body = serde_json::to_string(item)?;
        let stage: Stage = item.stage();
        let mut conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = conn.transaction()?;
        let sql = if item.revision == 1 {
            "INSERT INTO feedback(id,revision,stage,updated_at,last_change,body)
             VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO NOTHING"
        } else {
            "UPDATE feedback SET revision=?2,stage=?3,updated_at=?4,last_change=?5,body=?6
             WHERE id=?1 AND revision=?2-1"
        };
        if tx.execute(
            sql,
            params![
                item.id,
                item.revision,
                serde_json::to_value(stage)?.as_str(),
                item.updated_at,
                change,
                body
            ],
        )? != 1
        {
            return Ok(false);
        }
        if let Some(state) = engine {
            Self::upsert_engine_state(&tx, &serde_json::to_string(state)?, &item.updated_at)?;
        }
        tx.commit()?;
        Ok(true)
    }
}
