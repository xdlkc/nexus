# 003 — Polymorphic Worker Pool & Multi-Harness Drivers (`src/workers/`)

## 1. Priority-Aware Concurrency (`WorkerSlots`)

A single resident Router orchestrates $N$ concurrent Worker assignments (`max_concurrent_workers`, default `4`). To prevent long-running background tickets from starving interactive human follow-ups:

- **General Launches** (`NewTicket` or `Observe -> Auto` proactive tasks) may consume up to $N - 1$ slots when $N \ge 2$.
- **Human Wakeups** (resuming or delivering a human message to a subscribed `Ticket`) may use all $N$ slots, guaranteeing that human replies in Feishu or GitHub PRs never queue behind speculative background tasks.

---

## 2. Multi-Repo `git worktree` Lifecycle

Every `Ticket` owns a dedicated directory `<worktree_root>/<short_name>` on branch `agent/<short_name>`:

1. **`prepare_worktree(repo_checkout, worktree_dir, branch_name)`**:
   - Runs `git worktree add -B agent/<short_name> <worktree_dir> HEAD` if the worktree does not yet exist.
   - If the `Ticket` is switching Harnesses mid-flight (`Assignment #1 -> Assignment #2`), the existing worktree and all uncommitted/committed changes are preserved intact.
2. **`capture_git_status_diff(worktree_dir)`**:
   - Captures `git status --short` + `git diff --stat` when switching `(HarnessKind, provider, model, ThinkEffort)` so the incoming Harness receives an exact snapshot inside its `HandoffCard`.

### Workspace launch checks

Select a profile per repository in **Toolchain → 工作区启动检查** or send a partial update to `POST /api/config`. Use full `owner/name` keys. Omitted repositories keep their settings. New and legacy configurations default to `disabled`.

```json
{
  "workspace_profiles": {
    "example/library": { "profile": "rust-locked" },
    "example/console": { "profile": "rust-web", "bootstrap": true }
  }
}
```

- `rust-locked` requires `Cargo.toml` and `Cargo.lock`, probes Cargo and runs `cargo metadata --locked --format-version 1` with a 30-second timeout. The launch prompt recommends `cargo test --locked`.
- `rust-web` also validates `web/package.json` and `web/package-lock.json`, probes Node and npm, and recommends `cd web && npm run build`. Each version probe has a five-second timeout. With `bootstrap: true`, a missing `web/node_modules` triggers `npm ci --ignore-scripts --no-audit --no-fund` in `web/` with a two-minute timeout. Installation is off by default.

Checks run in the verified worktree before the harness starts. A failure leaves the assignment blocked and its inputs unread. Inspect the `preflight` steps in the ticket trace, fix the reported problem in the preserved worktree or host toolchain, then send a follow-up to retry. If an interrupted installation left a partial `web/node_modules` directory, move it aside before retrying. To switch checks off, save `{"profile":"disabled"}` for that repository.

---

### Repository lessons

In **长期记忆 → 仓库经验**, select an `owner/repo` to inspect lessons and open the supporting assignment traces. Nexus uses fixed templates for a failed check followed by a passing alternative, workspace prerequisites and recovered GitHub publication failures. A passing preflight counts as a recovery when the same check blocked the previous attempt. Command arguments, output, conversation text and model responses stay out of the generated guidance.

SQLite keeps up to 32 lessons per repository in `runtime_settings["lessons/<owner/repo>"]`, with the latest 32 assignment links per lesson. Ranking uses the number of assignments with a recovery, then the number of observed failures, then the latest observation time. At launch, up to three unmuted lessons for the matching repository share a 1,200-character prompt budget. The global `MEMORY.md` editor is independent.

Use `GET /api/memory/lessons?repo=owner%2Frepo` for the ranked list. Send `POST /api/memory/lessons/{fingerprint}/mute` to mute a lesson. The optional JSON body `{"repo":"owner/repo","muted":false}` restores prompts for that lesson. Muting preserves evidence and counts.

---

## 3. Unified `WorkerHarnessDriver` & Concrete Drivers

All 6 Worker Harnesses implement a single `WorkerHarnessDriver` protocol and receive:
- `PATH` prepended with `<state_dir>/worker-bin` (`gh-agent`, `lark-bot`, `dws-agent`, `gws-agent`, `nexus-worker`)
- `GIT_CONFIG_GLOBAL=<state_dir>/worker-gitconfig`
- `NEXUS_TICKET_ID`, `NEXUS_ASSIGNMENT_ID`, `NEXUS_API_URL`
- Sensitive host credentials (`*_SECRET*`, `*_TOKEN*`, `*_KEY*`, `*_PASSWORD*`) scrubbed from subprocess environments when running external CLI agents.

| `HarnessKind` | Driver Implementation | CLI / Protocol Invocation | `ThinkEffort` Mapping |
| :--- | :--- | :--- | :--- |
| `pi-native` | `PiNativeDriver` | In-process Rust ReAct loop (`read_file`, `write_file`, `edit_file`, `run_command` with 5s auto-backgrounding, `job_output`, `kill_job`, `orchestrator_read`, `worker_report`) | **Phase-Aware**: starts at `ticket.think_effort` (`Planning`); auto-downgrades by 1 tier after first file edit (`Implementation`) |
| `pi-rpc` | `PiRpcDriver` | `pi --mode rpc --provider <p> --model <m>` (JSONL over `stdin`/`stdout`) | `{"type":"set_thinking_level","level":"<off\|minimal\|low\|medium\|high\|xhigh>"}` |
| `claude-code` | `ClaudeCodeDriver` | `claude -p --verbose --output-format stream-json --permission-mode bypassPermissions --model <m> --effort <low\|medium\|high\|max>` | `Minimal/Low -> low`, `Medium -> medium`, `High -> high`, `Xhigh -> max` |
| `codex` | `CodexDriver` | `codex exec --json --dangerously-bypass-approvals-and-sandbox -m <m> -c model_reasoning_effort="<minimal\|low\|medium\|high\|xhigh>"` | Maps directly to `model_reasoning_effort` |
| `opencode` | `OpencodeDriver` | `opencode run --format json --model <provider>/<model>` | Passed via `--variant` / prompt header |
| `agy` | `AgyDriver` | `agy -p <prompt> --output-format stream-json --mode auto --disable-slash-commands [--model <slug>] [--effort <low\|medium\|high\|xhigh>]` | Passes `--effort` for base models; omits `--effort` for effort-suffixed slugs (e.g. `gemini-4-carbon-high`) and Orchestrator models |

### Google Antigravity (`agy`) Official Compliance

Nexus integrates Google Antigravity CLI (`agy`) strictly within the [Google Antigravity Additional Terms of Service](https://antigravity.google/terms) and official [Headless mode documentation](https://antigravity.google/docs/cli/headless):

- **Unmodified official runtime**: Nexus invokes the unmodified `agy` binary in official headless mode (`-p` + `--output-format stream-json --mode auto --disable-slash-commands`), running in Antigravity's OS terminal sandbox (`--mode auto`) and respecting the local user's `~/.gemini/antigravity-cli/settings.json` permissions instead of forcing `--dangerously-skip-permissions`.
- **Zero credential extraction or proxying**: Nexus never reads, extracts, or reuses Antigravity OAuth tokens, keyring entries, or private endpoints, never passes undocumented internal flags, and never uses `agy` as a raw model proxy for `pi-native` or external `LlmClient` loops.
- **Single-user local execution & cached discovery**: `agy` runs on the local user's own authenticated session (`agy` interactive sign-in). Model catalog discovery via `agy models` (`GET /api/worker/models`) is cached in memory with a 60-second TTL to prevent repeated polling.
- **Model / effort conflict avoidance**: Because `agy models` publishes effort-suffixed slugs (such as `gemini-4-carbon-high`) and fixed-budget Orchestrator models (`gemini-pro-orchestrator*`), `agy_effort_flag` only passes `--effort` when the selected model accepts standalone effort overrides.

### Console model choices

The default Worker settings and live target switch dialog load provider/model suggestions
from the installed `pi --list-models` catalog through `GET /api/worker/models`.
Changing the engine or provider selects a matching model; loading saved settings preserves
custom IDs. Inputs also accept custom values when Pi is missing or its catalog fails.
`pi-rpc` lists the complete Pi catalog. `pi-native` lists only Anthropic and OpenAI,
matching its HTTP transports; it still requires Nexus environment credentials and does
not inherit Pi OAuth credentials or custom provider endpoints.

### GitHub issue completion

Workers read the issue and comments, finish implementation and verification, and publish or update a PR from the ticket's branch. Nexus checks that the worktree is clean and that GitHub reports the same head commit in an open or merged PR. A finished investigation without a patch can report `ready` with a summary starting with `Read-only: `.

If a worker stops before delivery, Nexus queues at most one continuation per attempt with the same model, worktree, Git status and previous summary. It does not repeat an explicit wait for a person's answer, and reports the blocker if delivery still fails. If the daemon itself restarts while an assignment runs, Nexus marks the attempt blocked instead of launching a second worker into a potentially active worktree. A human follow-up can resume it once the previous worker has stopped. PRs are not merged automatically.

In auto mode, a new GitHub issue without an inline target prefers the enabled `bug_repro_fix` rule's configured Worker target. If an unfinished issue stops on a recognized missing-model error, Nexus can resume once on that configured target if it has not already tried it. PR closure does not trigger release commands; [release SOPs](006-sop.md) are invoked separately.

GitHub issue reports submitted through `POST /api/worker/report` must include the current `assignment_id`. The `nexus worker report` CLI supplies it from `NEXUS_ASSIGNMENT_ID`. Terminal reports are finalized only after the worker exits and Nexus checks the result.

Regression checks: `cargo test` and `node --test tests/dashboard/model_choices.cjs`.
