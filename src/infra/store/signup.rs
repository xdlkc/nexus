//! One bounded sheet per row. Read, validate, reserve and save inside BEGIN IMMEDIATE,
//! including when another process has its own SQLite connection to the same database.
use super::SqliteStore;
use crate::core::signup::{Error, Manage, Organizer, Participant, Respond, Result, Sheet, now};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::sync::MutexGuard;

pub(super) fn initialize(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS signup_sheets (
        id INTEGER PRIMARY KEY,
        token TEXT NOT NULL UNIQUE,
        data TEXT NOT NULL
    );",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Summary {
    id: i64,
    title: String,
    demo: bool,
}

enum Lookup<'a> {
    Organizer(i64),
    Participant(&'a str),
}

impl SqliteStore {
    fn signup_conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| Error::Storage(anyhow::anyhow!("store unavailable")))
    }

    pub(crate) fn signup_list(&self) -> Result<Vec<Summary>> {
        let conn = self.signup_conn()?;
        let mut query = conn.prepare(
            "SELECT id, json_extract(data, '$.rules.title'), json_extract(data, '$.demo')
             FROM signup_sheets ORDER BY id DESC",
        )?;
        let rows = query.query_map([], |row| {
            Ok(Summary {
                id: row.get(0)?,
                title: row.get(1)?,
                demo: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn create_signup(&self, prompt: &str, demo: bool) -> Result<Organizer> {
        let sheet = Sheet::new(prompt, demo)?;
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes)
            .map_err(|_| Error::Storage(anyhow::anyhow!("random id unavailable")))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let conn = self.signup_conn()?;
        conn.execute(
            "INSERT INTO signup_sheets (token, data) VALUES (?1, ?2)",
            params![token, serde_json::to_string(&sheet)?],
        )?;
        Ok(sheet.organizer(conn.last_insert_rowid(), token))
    }

    fn signup_sheet(
        &self,
        key: Lookup,
        change: Option<impl FnOnce(&mut Sheet) -> Result<()>>,
    ) -> Result<(i64, String, Sheet)> {
        let mut conn = self.signup_conn()?;
        let behavior = if change.is_some() {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = conn.transaction_with_behavior(behavior)?;
        let (sql, param): (_, &dyn rusqlite::ToSql) = match &key {
            Lookup::Organizer(id) => (
                "SELECT id, token, data FROM signup_sheets WHERE id = ?1",
                id,
            ),
            Lookup::Participant(token) => (
                "SELECT id, token, data FROM signup_sheets WHERE token = ?1",
                token,
            ),
        };
        let (id, token, data): (i64, String, String) = tx
            .query_row(sql, [param], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or(Error::Missing)?;
        let mut sheet: Sheet = serde_json::from_str(&data)?;
        if matches!(key, Lookup::Participant(_)) && !sheet.published {
            return Err(Error::Missing);
        }
        sheet.expire(&now().format("%Y-%m-%d %H:%M").to_string())?;
        if let Some(update) = change {
            update(&mut sheet)?;
            tx.execute(
                "UPDATE signup_sheets SET data = ?1 WHERE id = ?2",
                params![serde_json::to_string(&sheet)?, id],
            )?;
        }
        tx.commit()?;
        Ok((id, token, sheet))
    }

    pub(crate) fn manage_signup(
        &self,
        id: i64,
        change: Option<(u64, Manage)>,
    ) -> Result<Organizer> {
        let update = change.map(|(revision, action)| {
            move |s: &mut Sheet| {
                s.check(revision, false)?;
                s.manage(action)
            }
        });
        let (id, token, sheet) = self.signup_sheet(Lookup::Organizer(id), update)?;
        Ok(sheet.organizer(id, token))
    }

    pub(crate) fn participate(
        &self,
        token: &str,
        owner: &str,
        change: Option<(u64, Respond)>,
    ) -> Result<Participant> {
        let update = change.map(|(revision, action)| {
            move |s: &mut Sheet| {
                s.check(revision, matches!(action, Respond::Join { .. }))?;
                s.respond(owner, action)
            }
        });
        let (_, _, sheet) = self.signup_sheet(Lookup::Participant(token), update)?;
        Ok(sheet.participant(Some(owner)))
    }
}
