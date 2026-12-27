//! A compact return-visit index. Original text, notes and history load only on demand.
use super::SqliteStore;
use crate::core::{
    engine::EngineState,
    plans::{Plan, SAMPLE_SOURCE},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

pub(super) fn initialize(conn: &Connection) -> anyhow::Result<()> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_plans (
            id TEXT PRIMARY KEY, title TEXT NOT NULL, revision INTEGER NOT NULL,
            remaining INTEGER NOT NULL, total INTEGER NOT NULL, next_on TEXT,
            updated_at TEXT NOT NULL, last_change TEXT NOT NULL, body TEXT NOT NULL,
            archived INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    let has_archive = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('work_plans') WHERE name='archived')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !has_archive {
        tx.execute_batch("ALTER TABLE work_plans ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;")?;
    }
    tx.commit()?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Digest {
    revision: i64,
    remaining: i64,
    next_on: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    title: String,
    revision: u32,
    remaining: u32,
    total: u32,
    next_on: Option<String>,
    created_at: Option<String>,
    updated_at: String,
    archived: bool,
    is_example: bool,
    same_source: bool,
}

impl SqliteStore {
    pub(crate) fn plan_digest(&self) -> anyhow::Result<Digest> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(conn.query_row(
            "SELECT COALESCE(sum(revision),0),
                    COALESCE(sum(remaining) FILTER (WHERE archived=0),0),
                    min(next_on) FILTER (WHERE archived=0)
             FROM work_plans",
            [],
            |row| {
                Ok(Digest {
                    revision: row.get(0)?,
                    remaining: row.get(1)?,
                    next_on: row.get(2)?,
                })
            },
        )?)
    }

    pub(crate) fn plan_summaries(&self) -> anyhow::Result<Vec<Summary>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut stmt = conn.prepare(
            "WITH summaries AS (
                SELECT id,title,revision,remaining,total,next_on,updated_at,archived,
                       json_extract(body,'$.created_at') AS created_at,
                       json_extract(body,'$.source') AS source
                FROM work_plans
             )
             SELECT id,title,revision,remaining,total,next_on,updated_at,created_at,archived,
                    source=?1, count(*) OVER (PARTITION BY archived,source)>1
             FROM summaries
             ORDER BY archived, CASE WHEN archived=0 THEN remaining=0 END,
                      CASE WHEN archived=0 THEN next_on IS NULL END,
                      CASE WHEN archived=0 THEN next_on END, updated_at DESC, id",
        )?;
        let rows = stmt.query_map([SAMPLE_SOURCE], |row| {
            Ok(Summary {
                id: row.get(0)?,
                title: row.get(1)?,
                revision: row.get(2)?,
                remaining: row.get(3)?,
                total: row.get(4)?,
                next_on: row.get(5)?,
                updated_at: row.get(6)?,
                created_at: row.get(7)?,
                archived: row.get(8)?,
                is_example: row.get(9)?,
                same_source: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn load_plan(&self, id: &str) -> anyhow::Result<Option<(Plan, String)>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT body, last_change FROM work_plans WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(body, change)| Ok((serde_json::from_str(&body)?, change)))
            .transpose()
    }

    /// Compare-and-swap the plan and (only on dispatch) publish the ticket snapshot together.
    pub(crate) fn save_plan(
        &self,
        plan: &Plan,
        change: &str,
        state: Option<&EngineState>,
    ) -> anyhow::Result<bool> {
        let body = serde_json::to_string(plan)?;
        let remaining = plan.open_items().count() as u32;
        let next_on = plan
            .open_items()
            .filter_map(|i| i.revisit_on.as_deref())
            .min();
        let mut conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = conn.transaction()?;
        let sql = if plan.revision == 1 {
            "INSERT INTO work_plans(id,title,revision,remaining,total,next_on,updated_at,last_change,body,archived)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(id) DO NOTHING"
        } else {
            "UPDATE work_plans SET title=?2, revision=?3, remaining=?4, next_on=?6,
                                   updated_at=?7, last_change=?8, body=?9, archived=?10
             WHERE id=?1 AND revision=?3-1"
        };
        if tx.execute(
            sql,
            params![
                plan.id,
                plan.title,
                plan.revision,
                remaining,
                plan.items.len() as u32,
                next_on,
                plan.updated_at,
                change,
                body,
                plan.archived,
            ],
        )? != 1
        {
            return Ok(false);
        }
        if let Some(engine) = state {
            Self::upsert_engine_state(&tx, &serde_json::to_string(engine)?, &plan.updated_at)?;
        }
        tx.commit()?;
        Ok(true)
    }
}
