//! Serialize policy reads, limit checks and debits across SQLite connections.

use super::{EngineState, SqliteStore};
use crate::infra::budgets::{
    Allocation, BudgetPolicy, BudgetUsage, DEFAULT_NATIVE_MAX_TURNS, Launch, RepoUsage,
    Reservation, TicketUsage,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, TransactionBehavior, params};

const POLICY_KEY: &str = "budgets";
const DAY_MS: i64 = 86_400_000;

pub(super) fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS execution_debits (
            id INTEGER PRIMARY KEY,
            ticket_id TEXT NOT NULL,
            assignment_id TEXT NOT NULL,
            repo TEXT NOT NULL,
            target_json TEXT NOT NULL,
            credits INTEGER NOT NULL CHECK (credits > 0),
            kind TEXT NOT NULL,
            started_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS execution_debits_ticket ON execution_debits(ticket_id);
        CREATE INDEX IF NOT EXISTS execution_debits_repo_time ON execution_debits(repo, started_at_ms);
        CREATE INDEX IF NOT EXISTS execution_debits_time ON execution_debits(started_at_ms);",
    )
}

fn read_policy(conn: &Connection) -> anyhow::Result<Option<BudgetPolicy>> {
    BudgetPolicy::from_setting(SqliteStore::read_setting(conn, POLICY_KEY)?.unwrap_or_default())
}

fn utc_day(at: DateTime<Utc>) -> (i64, i64) {
    let start = at.timestamp_millis().div_euclid(DAY_MS) * DAY_MS;
    (start, start + DAY_MS)
}

impl SqliteStore {
    pub fn budget_policy(&self) -> anyhow::Result<Option<BudgetPolicy>> {
        let conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        read_policy(&conn)
    }

    pub fn set_budget_policy(
        &self,
        policy: Option<&BudgetPolicy>,
        now: &str,
    ) -> anyhow::Result<()> {
        if let Some(policy) = policy {
            policy.validate()?;
        }
        self.set_setting(POLICY_KEY, &serde_json::to_value(policy)?, now)
    }

    /// Call only after acquiring a slot and validating the workspace and assignment.
    /// Issue workers checkpoint their running state in the same commit as the debit.
    pub fn reserve_launch(
        &self,
        launch: &Launch<'_>,
        at: DateTime<Utc>,
        checkpoint: Option<&EngineState>,
    ) -> anyhow::Result<Reservation> {
        let mut conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let policy = read_policy(&tx)?;
        if let Some(policy) = &policy {
            let credits = policy.credits(launch.target);
            let repo = launch.repo.unwrap_or_default().trim().to_ascii_lowercase();
            if let Some(reason) = denied(&tx, policy, launch, &repo, credits, at)? {
                return Ok(Reservation::Denied { reason });
            }
            tx.execute(
                "INSERT INTO execution_debits
                    (ticket_id, assignment_id, repo, target_json, credits, kind, started_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    launch.ticket_id,
                    launch.assignment_id,
                    repo,
                    serde_json::to_string(launch.target)?,
                    credits,
                    launch.kind.as_str(),
                    at.timestamp_millis(),
                ],
            )?;
        }
        if let Some(state) = checkpoint {
            Self::upsert_engine_state(&tx, &serde_json::to_string(state)?, &at.to_rfc3339())?;
        }
        tx.commit()?;
        Ok(Reservation::Granted {
            native_max_turns: policy.map_or(DEFAULT_NATIVE_MAX_TURNS, |p| p.native_max_turns)
                as usize,
        })
    }

    /// Daily allocations share one UTC window and one read snapshot. Ticket caps
    /// and attempt counts span all days, including earlier versions of the policy.
    pub fn budget_usage(&self, at: DateTime<Utc>) -> anyhow::Result<BudgetUsage> {
        let mut conn = self.conn.lock().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = conn.transaction()?;
        let policy = read_policy(&tx)?;
        let (day_start_ms, end) = utc_day(at);
        let limits = policy.as_ref();
        let repositories = tx
            .prepare(
                "SELECT repo, SUM(credits) AS used FROM execution_debits
                 WHERE started_at_ms >= ?1 AND started_at_ms < ?2
                 GROUP BY repo ORDER BY used DESC, repo",
            )?
            .query_map(params![day_start_ms, end], |row| {
                Ok(RepoUsage {
                    repo: row.get(0)?,
                    credits: Allocation::new(row.get(1)?, limits.and_then(|p| p.repo_daily_cap)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let top_tickets = tx
            .prepare(
                "SELECT ticket_id, COUNT(*), SUM(credits) AS used FROM execution_debits
                 GROUP BY ticket_id ORDER BY used DESC, ticket_id LIMIT 10",
            )?
            .query_map([], |row| {
                Ok(TicketUsage {
                    ticket_id: row.get(0)?,
                    attempts: row.get(1)?,
                    credits: Allocation::new(row.get(2)?, limits.and_then(|p| p.ticket_credit_cap)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let global = Allocation::new(
            repositories.iter().map(|r| r.credits.used).sum(),
            limits.and_then(|p| p.global_daily_cap),
        );
        Ok(BudgetUsage {
            policy,
            day_start_ms,
            global,
            repositories,
            top_tickets,
        })
    }
}

fn denied(
    conn: &Connection,
    policy: &BudgetPolicy,
    launch: &Launch<'_>,
    repo: &str,
    credits: u32,
    at: DateTime<Utc>,
) -> anyhow::Result<Option<String>> {
    if let Some(seconds) = policy.max_ticket_age_seconds {
        let Ok(created) = DateTime::parse_from_rfc3339(launch.ticket_created_at) else {
            return Ok(Some(
                "Cannot verify ticket age. Check the ticket creation time.".into(),
            ));
        };
        let age = at.signed_duration_since(created).num_seconds();
        if age >= i64::from(seconds) {
            return Ok(Some(format!(
                "Ticket age limit reached ({age}s of {seconds}s)."
            )));
        }
    }
    let over = |name: &str, used: i64, cap: u32| {
        (used > i64::from(cap) - i64::from(credits)).then(|| {
            format!("{name} credit cap would be exceeded. {used} of {cap} used, {credits} estimated for this attempt.")
        })
    };
    if policy.max_attempts.is_some() || policy.ticket_credit_cap.is_some() {
        let (attempts, used): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(credits), 0) FROM execution_debits WHERE ticket_id = ?1",
            [launch.ticket_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if let Some(max) = policy.max_attempts
            && attempts >= i64::from(max)
        {
            return Ok(Some(format!(
                "Ticket attempt limit reached ({attempts} of {max})."
            )));
        }
        if let Some(cap) = policy.ticket_credit_cap
            && let Some(reason) = over("Ticket", used, cap)
        {
            return Ok(Some(reason));
        }
    }
    let (start, end) = utc_day(at);
    if let Some(cap) = policy.repo_daily_cap {
        let used = conn.query_row(
            "SELECT COALESCE(SUM(credits), 0) FROM execution_debits
             WHERE repo = ?1 AND started_at_ms >= ?2 AND started_at_ms < ?3",
            params![repo, start, end],
            |row| row.get(0),
        )?;
        if let Some(reason) = over("Repository daily", used, cap) {
            return Ok(Some(format!("{reason} Daily credits reset at 00:00 UTC.")));
        }
    }
    if let Some(cap) = policy.global_daily_cap {
        let used = conn.query_row(
            "SELECT COALESCE(SUM(credits), 0) FROM execution_debits
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2",
            params![start, end],
            |row| row.get(0),
        )?;
        return Ok(over("Global daily", used, cap)
            .map(|reason| format!("{reason} Daily credits reset at 00:00 UTC.")));
    }
    Ok(None)
}
