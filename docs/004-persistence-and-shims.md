# 004 — Persistence, Credential Shims & Watchdog (`src/infra/`)

## 1. SQLite Transactional Store (`src/infra/store.rs`)

Nexus persists all state in `<state_dir>/nexus.db` using SQLite in `WAL` (`Write-Ahead Logging`) mode:

- `engine_state (id INTEGER PRIMARY KEY CHECK (id = 1), state_json TEXT NOT NULL, updated_at TEXT NOT NULL)`
- `source_cursors (source_id TEXT NOT NULL, cursor_key TEXT NOT NULL, cursor_val TEXT NOT NULL, updated_at TEXT NOT NULL, PRIMARY KEY (source_id, cursor_key))`
- `runtime_settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL)`
- `execution_debits (id, ticket_id, assignment_id, repo, target_json, credits, kind, started_at_ms)`
- `retest_formats (repo PRIMARY KEY, version, pattern, enabled)`
- `retest_drafts (repo, number, ticket_id, title, merged_at, format_version, body, revision, reviewed, PRIMARY KEY (repo, number))`
- `work_plans (id PRIMARY KEY, title, revision, remaining, total, next_on, updated_at, last_change, body)`

[Work plans](010-work-plans.md) store the original request, individual follow-up dates, notes and up to five previous versions of each item outside the engine snapshot. The overview includes only aggregate counts and the earliest pending day. Dispatch commits the plan links and the engine snapshot together. A plan ticket carries an optional `plan_id`. It requires the selected checkout and skips global memory injection and automatic consolidation.

[Retest drafts](008-retest-drafts.md) are local to this console instance. The GitHub poll commits any new draft in the same transaction as the engine snapshot and source cursors. Subsequent format and draft edits use separate versions and leave the engine untouched.

Every domain transition (`receive_trigger`, `accept_ticket`, `switch_execution_target`, `record_worker_report`, `thread_closed`) commits atomically to `engine_state` together with any queued `OutboxMessage` and `Effect` records.

### Worker execution budgets

Use **Settings → 执行预算** or `GET /api/settings/budgets` to inspect the policy. A missing policy disables accounting and keeps the default 28 Pi Native turns. `POST /api/settings/budgets` replaces the policy for subsequent attempts. For example, this policy gives each ticket up to four attempts within 24 hours of creation.

```json
{
  "policy": {
    "ticket_credit_cap": 12,
    "repo_daily_cap": 80,
    "global_daily_cap": 200,
    "max_attempts": 4,
    "max_ticket_age_seconds": 86400,
    "native_max_turns": 16,
    "target_weights": { "pi-native": 1, "codex": 3, "codex:openai/example:high": 5 }
  }
}
```

Credits estimate worker resource allocation. Actual billing depends on the provider. A target matches the most specific weight available, in order of `harness:provider/model:effort`, `harness:provider/model`, then `harness`. The default cost is one credit. Weights, attempt limits, age limits and turn counts must be positive integers. Omit a cap or use `null` for unlimited use. A zero credit cap pauses new launches.

SQLite reserves each launch, automatic continuation and Pi-to-CLI fallback separately. Failed attempts count. Slot requeues, failed workspace checks and refused launches cost nothing. Ticket credit and attempt totals span the ticket’s lifetime. Repository and global allocations reset at 00:00 UTC. When a limit prevents launch, Nexus posts one `Waiting` report. Reply to the ticket after adjusting the limit or restoring available credits.

`GET /api/budgets/usage` returns daily global and repository allocations, the ten highest-consuming tickets by lifetime credits, and current budget holds. Posting `{"policy": null}` disables future debits and retains prior usage. Re-enabling the policy counts those debits at their original weights.

---

## 2. Credential-Isolated Shims (`src/infra/shims.rs`)

Workers run with raw `*_SECRET*`, `*_TOKEN*`, `*_KEY*`, and `*_PASSWORD*` environment variables scrubbed. Instead, Nexus provisions executable (`0755`) wrappers in `<state_dir>/worker-bin/` and a dedicated `<state_dir>/worker-gitconfig`:

- **`gh-agent`**: Wraps `gh`, injecting the configured GitHub bot token or `GH_CONFIG_DIR` only inside the `gh` child process.
- **`lark-bot`**: Wraps `lark-cli`, binding the configured Feishu profile (`--profile <profile>`).
- **`gws-agent`**: Wraps `gws` for Google Workspace operations.
- **`dws-agent`**: Wraps `dws` for DingTalk Workspace operations.
- **`nexus-worker`**: Wraps `nexus worker ...` callbacks (`report`, `read`, `handback`, `switch-target`).
- **`worker-gitconfig`**: Rewrites `git@github.com:` SSH URLs to `https://github.com/` and delegates git authentication to `!gh-agent auth git-credential`.

---

## 3. Durable Effects & Outbox Delivery (`src/infra/effects.rs`)

Side effects queued in `EngineState.effects` (`RunEval`, `LaunchAssignment`, `DeliverInputs`, `SendOutbox`) are drained by the runtime control loop with exponential backoff (`min(1000 * 2^attempts, 60_000)` ms, max 5 attempts). Outbound messages (`OutboxMessage`) enforce the 100-word limit on IM channels and are delivered in causal order per conversation.

---

## 4. Dual-Layer Watchdog (`src/infra/watchdog.rs`)

The Watchdog monitors active Worker assignments across two dimensions:
1. **System Health**: Detects crashed subprocesses or stalled heartbeats.
2. **Semantic Health via `Jev`**: Feeds the Worker's recent command/output trace into `Jev` (`is_looping` and `is_drifting` boolean questions). When `p >= 0.85`, the Watchdog automatically escalates `ThinkEffort` (`ThinkEffort::escalate()`) and invokes `Engine::switch_execution_target` with a `HandoffCard` so the retried Assignment starts with higher reasoning capacity and explicit awareness of the prior failure.
