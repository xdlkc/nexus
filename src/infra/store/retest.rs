//! Keep local formats and copy out of the engine snapshot, Memory and Outbox.
use super::SqliteStore;
use crate::infra::retest::{Source, render};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS retest_formats (
            repo TEXT PRIMARY KEY,
            version INTEGER NOT NULL,
            pattern TEXT NOT NULL,
            enabled INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS retest_drafts (
            repo TEXT NOT NULL,
            number TEXT NOT NULL,
            ticket_id TEXT NOT NULL,
            title TEXT NOT NULL,
            merged_at TEXT NOT NULL,
            format_version INTEGER NOT NULL,
            body TEXT NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1,
            reviewed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (repo, number)
        );
        CREATE INDEX IF NOT EXISTS retest_pending ON retest_drafts(repo, reviewed);",
    )
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Format {
    pub version: u32,
    pub pattern: String,
    pub enabled: bool,
}

#[derive(Serialize, Default)]
pub(crate) struct Status {
    pub version: u32,
    pub enabled: bool,
    pub pending: u32,
}

#[derive(Serialize)]
pub(crate) struct Draft {
    pub number: String,
    pub ticket_id: String,
    pub title: String,
    pub merged_at: String,
    pub format_version: u32,
    pub body: String,
    pub revision: u32,
    pub reviewed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    pub number: String,
    pub body: String,
    pub revision: u32,
    pub reviewed: bool,
}

fn read_format(conn: &Connection, repo: &str) -> rusqlite::Result<Option<Format>> {
    conn.query_row(
        "SELECT version, pattern, enabled FROM retest_formats WHERE repo = ?1",
        [repo],
        |row| {
            Ok(Format {
                version: row.get(0)?,
                pattern: row.get(1)?,
                enabled: row.get(2)?,
            })
        },
    )
    .optional()
}

/// Run inside the GitHub checkpoint. Losing the cursor or losing the draft
/// rolls back both. The PR key also protects a previously edited copy.
pub(super) fn prepare(conn: &Connection, source: &Source) -> anyhow::Result<()> {
    let Some(format) = read_format(conn, &source.repo)?.filter(|f| f.enabled) else {
        return Ok(());
    };
    let body = render(&format.pattern, source)
        .ok_or_else(|| anyhow::anyhow!("invalid saved retest format"))?;
    conn.execute(
        "INSERT INTO retest_drafts (repo, number, ticket_id, title, merged_at, format_version, body)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(repo, number) DO NOTHING",
        params![source.repo, source.number, source.ticket_id, source.title, source.at, format.version, body],
    )?;
    Ok(())
}

impl SqliteStore {
    pub(crate) fn retest_status(&self) -> anyhow::Result<BTreeMap<String, Status>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut stmt = conn.prepare(
            "SELECT repo, version, enabled, (SELECT count(*) FROM retest_drafts d
               WHERE d.repo = f.repo AND reviewed = 0) FROM retest_formats f",
        )?;
        Ok(stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    Status {
                        version: row.get(1)?,
                        enabled: row.get(2)?,
                        pending: row.get(3)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn retest_book(&self, repo: &str) -> anyhow::Result<(Option<Format>, Vec<Draft>)> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut stmt = conn.prepare(
            "SELECT number, ticket_id, title, merged_at, format_version, body, revision, reviewed
             FROM retest_drafts WHERE repo = ?1 ORDER BY reviewed, merged_at DESC, length(number) DESC, number DESC",
        )?;
        let drafts = stmt
            .query_map([repo], |row| {
                Ok(Draft {
                    number: row.get(0)?,
                    ticket_id: row.get(1)?,
                    title: row.get(2)?,
                    merged_at: row.get(3)?,
                    format_version: row.get(4)?,
                    body: row.get(5)?,
                    revision: row.get(6)?,
                    reviewed: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok((read_format(&conn, repo)?, drafts))
    }

    pub(crate) fn save_retest_format(
        &self,
        repo: &str,
        mut next: Format,
    ) -> anyhow::Result<Option<Format>> {
        let mut conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = read_format(&tx, repo)?;
        if let Some(current) = &previous
            && current.pattern == next.pattern
            && current.enabled == next.enabled
        {
            return Ok(previous);
        }
        if previous.as_ref().map_or(0, |f| f.version) != next.version {
            return Ok(None);
        }
        next.version += 1;
        tx.execute(
            "INSERT INTO retest_formats (repo, version, pattern, enabled) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(repo) DO UPDATE SET version=excluded.version, pattern=excluded.pattern, enabled=excluded.enabled",
            params![repo, next.version, next.pattern, next.enabled],
        )?;
        tx.commit()?;
        Ok(Some(next))
    }

    pub(crate) fn edit_retest_draft(
        &self,
        repo: &str,
        mut edit: Edit,
    ) -> anyhow::Result<Option<Edit>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let saved = conn
            .query_row(
                "UPDATE retest_drafts SET body=?3, reviewed=?4,
             revision=revision + (body != ?3 OR reviewed != ?4)
             WHERE repo=?1 AND number=?2 AND (revision=?5 OR (body=?3 AND reviewed=?4))
             RETURNING revision",
                params![repo, edit.number, edit.body, edit.reviewed, edit.revision],
                |row| row.get(0),
            )
            .optional()?;
        Ok(saved.map(|revision| {
            edit.revision = revision;
            edit
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::EngineState;

    #[test]
    fn cursor_failure_rolls_back_draft_and_duplicate_never_replaces_edits() -> anyhow::Result<()> {
        let store = SqliteStore::open_in_memory()?;
        let state = EngineState::default();
        let repo = "demo/export";
        store.save_retest_format(
            repo,
            Format {
                version: 0,
                enabled: true,
                pattern: "复测 {{任务}}".into(),
            },
        )?;
        let merges = [Source {
            repo: repo.into(),
            number: "41".into(),
            title: "重试".into(),
            ..Source::default()
        }];
        store.conn.lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_poll BEFORE INSERT ON source_cursors
             BEGIN SELECT RAISE(ABORT, 'cursor rejected'); END;",
        )?;
        let commit = || {
            store.save_poll_with_merges(
                &state,
                "gh",
                &[("since".into(), "next".into())],
                "now",
                &merges,
            )
        };
        assert!(commit().is_err());
        assert!(store.load_engine_state()?.is_none());
        assert!(store.retest_book(repo)?.1.is_empty());
        store
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_poll")?;
        commit()?;
        assert_eq!(store.retest_book(repo)?.1[0].body, "复测 重试");
        store.edit_retest_draft(
            repo,
            Edit {
                number: "41".into(),
                body: "我的版本".into(),
                revision: 1,
                reviewed: true,
            },
        )?;
        commit()?;
        let (_, drafts) = store.retest_book(repo)?;
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].body, "我的版本");
        assert_eq!(drafts[0].revision, 2);
        assert!(drafts[0].reviewed);
        Ok(())
    }
}
