//! Immutable HTML baselines are shared by content. Keep the comparison,
//! including the single delivery draft, outside the polled engine snapshot.
use super::SqliteStore;
use crate::core::comparisons::{Comparison, Error, Start, TEMPLATE, Update};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

pub(super) fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS comparison_templates (
            hash TEXT PRIMARY KEY, html TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS comparisons (
            id TEXT PRIMARY KEY,
            body TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS comparison_writes (
            id TEXT NOT NULL, revision INTEGER NOT NULL, digest TEXT NOT NULL,
            PRIMARY KEY (id, revision)
        );",
    )
}

#[derive(Serialize)]
pub(crate) struct Summary {
    id: String,
    prompt: String,
    demo: bool,
    status: String,
    updated_at: String,
}

fn read(conn: &Connection, id: &str) -> Result<Comparison, Error> {
    let text: String = conn
        .query_row("SELECT body FROM comparisons WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(Error::Missing)?;
    serde_json::from_str(&text).map_err(|_| Error::Storage)
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

impl SqliteStore {
    pub(crate) fn comparisons(&self) -> Result<Vec<Summary>, Error> {
        let conn = self.conn.lock().map_err(|_| Error::Storage)?;
        let mut stmt = conn.prepare(
            "SELECT id, json_extract(body, '$.prompt'), json_extract(body, '$.demo'),
                    json_extract(body, '$.outcome.status'), json_extract(body, '$.updated_at')
             FROM comparisons ORDER BY 5 DESC, rowid DESC",
        )?;
        stmt.query_map([], |r| {
            Ok(Summary {
                id: r.get(0)?,
                prompt: r.get(1)?,
                demo: r.get(2)?,
                status: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()
        .map_err(Into::into)
    }

    pub(crate) fn comparison(&self, id: &str) -> Result<Comparison, Error> {
        let conn = self.conn.lock().map_err(|_| Error::Storage)?;
        read(&conn, id)
    }

    pub(crate) fn comparison_template(&self, hash: &str) -> Result<String, Error> {
        let conn = self.conn.lock().map_err(|_| Error::Storage)?;
        Ok(conn.query_row(
            "SELECT html FROM comparison_templates WHERE hash=?1",
            [hash],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn start_comparison(&self, start: Start) -> Result<Comparison, Error> {
        let data = serde_json::to_vec(&start).map_err(|_| Error::Storage)?;
        let comparison = Comparison::start(start, now())?;
        let id = comparison.id.clone();
        // Don't include generated time or the currently deployed renderer
        // in the create receipt. A retry after an upgrade retains its baseline.
        self.write_comparison(&id, 0, &data, |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO comparison_templates VALUES (?1, ?2)",
                params![comparison.template, TEMPLATE],
            )?;
            Ok(comparison)
        })
    }

    pub(crate) fn change_comparison(&self, id: &str, update: Update) -> Result<Comparison, Error> {
        if update.revision == 0 {
            return Err(Error::Conflict);
        }
        let data = serde_json::to_vec(&update).map_err(|_| Error::Storage)?;
        self.write_comparison(id, update.revision, &data, |conn| {
            let mut comparison = read(conn, id)?;
            comparison.apply(update, now())?;
            Ok(comparison)
        })
    }

    // There can be only one accepted transition from a given revision.
    // Identical retries return the latest state without replaying the edit.
    fn write_comparison(
        &self,
        id: &str,
        revision: u32,
        data: &[u8],
        apply: impl FnOnce(&Connection) -> Result<Comparison, Error>,
    ) -> Result<Comparison, Error> {
        let digest = crate::core::comparisons::digest(data);
        let mut conn = self.conn.lock().map_err(|_| Error::Storage)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT digest FROM comparison_writes WHERE id=?1 AND revision=?2",
                params![id, revision],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            return if previous == digest {
                read(&tx, id)
            } else {
                Err(Error::Conflict)
            };
        }
        let comparison = apply(&tx)?;
        let body = serde_json::to_string(&comparison).map_err(|_| Error::Storage)?;
        tx.execute(
            "INSERT INTO comparisons VALUES (?1, ?2)
                    ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            params![id, body],
        )?;
        tx.execute(
            "INSERT INTO comparison_writes VALUES (?1, ?2, ?3)",
            params![id, revision, digest],
        )?;
        tx.commit()?;
        Ok(comparison)
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}
