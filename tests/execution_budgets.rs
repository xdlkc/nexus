use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Utc};
use nexus::config::NexusConfig;
use nexus::core::engine::Engine;
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ChannelAddress, ExecutionTarget, HarnessKind,
    ReportStatus, SourceKindId, ThinkEffort, Trigger,
};
use nexus::http::{SharedAppState, build_http_router};
use nexus::infra::budgets::{BudgetPolicy, Launch, LaunchKind, Reservation};
use nexus::infra::store::SqliteStore;
use nexus::router::jev_http::HeuristicJevClassifier;
use nexus::router::llm::{LlmClient, LlmCompletionRequest, LlmCompletionResponse, LlmToolCall};
use nexus::runtime::{NexusRuntime, RuntimeTickSummary};
use nexus::workers::dispatcher::LaunchPriority;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use tower::ServiceExt;

const REPO: &str = "acme/widget";
const CREATED: &str = "2026-01-01T00:00:00Z";
const SETTINGS: &str = "/api/settings/budgets";
const USAGE: &str = "/api/budgets/usage";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "nexus-budgets-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn target() -> ExecutionTarget {
    ExecutionTarget {
        harness: HarnessKind::PiNative,
        provider: "mock".into(),
        model: "test".into(),
        think_effort: ThinkEffort::Low,
    }
}

fn reserve(store: &SqliteStore, ticket: &str, repo: &str, at: DateTime<Utc>) -> Reservation {
    store
        .reserve_launch(
            &Launch {
                ticket_id: ticket,
                ticket_created_at: CREATED,
                assignment_id: &format!("asg-{ticket}"),
                repo: Some(repo),
                target: &target(),
                kind: LaunchKind::Launch,
            },
            at,
            None,
        )
        .unwrap()
}

#[test]
fn concurrent_reservations_cannot_exceed_daily_cap() {
    let dir = TempDir::new();
    let path = dir.0.join("store.db");
    let store = SqliteStore::open(&path).unwrap();
    let policy = BudgetPolicy {
        global_daily_cap: Some(7),
        target_weights: [("pi-native".into(), 2)].into(),
        ..Default::default()
    };
    store.set_budget_policy(Some(&policy), CREATED).unwrap();
    let at = CREATED.parse().unwrap();
    // Separate connections exercise SQLite's transaction, not just the store mutex.
    let barrier = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let worker = SqliteStore::open(&path).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                reserve(&worker, &format!("t{i}"), &format!("acme/r{i}"), at)
            })
        })
        .collect();
    let mut accepted = 0;
    for thread in threads {
        match thread.join().unwrap() {
            Reservation::Granted { .. } => accepted += 1,
            Reservation::Denied { reason } => assert!(reason.contains("Global daily")),
        }
    }
    assert_eq!(accepted, 3);
    let usage = SqliteStore::open(&path).unwrap().budget_usage(at).unwrap();
    assert_eq!(usage.global.used, 6);
    assert_eq!(usage.global.remaining, Some(1));
    assert_eq!(usage.top_tickets.len(), 3);
    assert_eq!(usage.policy, Some(policy));
}

#[test]
fn utc_rollover_resets_daily_usage() {
    let store = SqliteStore::open_in_memory().unwrap();
    let policy = BudgetPolicy {
        repo_daily_cap: Some(2),
        global_daily_cap: Some(4),
        ticket_credit_cap: Some(4),
        target_weights: [
            ("pi-native".into(), 4),
            ("pi-native:mock/test".into(), 3),
            ("pi-native:mock/test:low".into(), 2),
        ]
        .into(),
        ..Default::default()
    };
    store.set_budget_policy(Some(&policy), CREATED).unwrap();
    let before = "2026-01-02T07:59:59.999+08:00".parse().unwrap();
    let after = "2026-01-02T08:00:00+08:00".parse().unwrap();
    assert!(matches!(
        reserve(&store, "a", REPO, before),
        Reservation::Granted { .. }
    ));
    assert!(matches!(reserve(&store, "b", "Acme/Widget", before),
        Reservation::Denied { reason } if reason.contains("Repository daily")));
    assert!(matches!(
        reserve(&store, "b", "acme/other", before),
        Reservation::Granted { .. }
    ));
    assert_eq!(store.budget_usage(after).unwrap().global.used, 0);
    assert!(matches!(
        reserve(&store, "a", REPO, after),
        Reservation::Granted { .. }
    ));
    assert!(matches!(reserve(&store, "a", "acme/other", after),
        Reservation::Denied { reason } if reason.contains("Ticket credit")));
    let usage = store.budget_usage(after).unwrap();
    assert_eq!(usage.global.used, 2);
    assert_eq!(usage.repositories.len(), 1);
    assert_eq!(usage.repositories[0].credits.remaining, Some(0));
    assert_eq!(usage.top_tickets[0].ticket_id, "a");
    assert_eq!(usage.top_tickets[0].credits.used, 4);
    assert_eq!(usage.top_tickets[0].attempts, 2);
    assert_eq!(store.budget_usage(before).unwrap().global.used, 4);
}

#[derive(Clone, Copy)]
enum Behavior {
    Wait,
    Fail,
    Unpublished,
    Loop,
}

struct Worker {
    behavior: Behavior,
    calls: AtomicUsize,
}

impl LlmClient for Worker {
    async fn complete(&self, _: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let (name, arguments) = match self.behavior {
            Behavior::Fail => anyhow::bail!("local Pi failure"),
            Behavior::Wait => (
                "worker_report",
                json!({"status":"waiting","question":"Which file?"}),
            ),
            Behavior::Unpublished => ("worker_report", json!({"status":"ready","summary":"Done"})),
            Behavior::Loop => ("read_file", json!({"path":"README.md"})),
        };
        Ok(LlmCompletionResponse {
            content: String::new(),
            tool_calls: vec![LlmToolCall {
                id: "test".into(),
                name: name.into(),
                arguments,
            }],
        })
    }
}

// Use a local origin and a real worktree to enter the issue publication path.
fn issue_checkout(dir: &TempDir) -> PathBuf {
    let repo = dir.0.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.test"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    let tree = git(&["write-tree"]);
    let head = git(&["commit-tree", &tree, "-m", "fixture"]);
    git(&["update-ref", "refs/heads/main", &head]);
    git(&["remote", "add", "origin", "."]);
    repo
}

struct Fixture {
    runtime: NexusRuntime<HeuristicJevClassifier, Worker>,
    ticket: String,
    dir: TempDir,
}

impl Fixture {
    fn new(behavior: Behavior, issue: bool) -> Self {
        let dir = TempDir::new();
        let mut config = NexusConfig::default_with_state_dir(dir.0.clone());
        config.max_concurrent_workers = 1;
        config.github.gh_bin = dir.0.join("no-gh");
        if issue {
            config
                .repositories
                .insert(REPO.into(), issue_checkout(&dir));
        }
        let mut engine = Engine::new(config.worktree_root.to_string_lossy());
        engine.receive_trigger(
            Trigger {
                id: "origin".into(),
                source_kind: if issue {
                    SourceKindId::Github
                } else {
                    SourceKindId::Slack
                },
                source_id: "local".into(),
                external_id: "1".into(),
                thread_key: if issue {
                    format!("github:issue:{REPO}#1")
                } else {
                    "web:local".into()
                },
                actor_id: "operator".into(),
                actor_is_bot: false,
                addressed_agent: true,
                text: "Fix the widget".into(),
                reply_to_trigger_id: None,
                inline_target: None,
                reply_channel: (!issue).then(|| ChannelAddress::GenericIm {
                    source_id: "local".into(),
                    source_kind: SourceKindId::Slack,
                    conversation_id: "test".into(),
                    thread_id: None,
                }),
                at: CREATED.into(),
                meta: Default::default(),
            },
            AdmissionStrength::Explicit,
        );
        engine.state.effects.clear(); // Accept directly in place of RunEval.
        let ticket = engine
            .accept_ticket(
                "origin",
                "Fix the widget",
                Some(REPO.into()),
                AdmissionStrength::Explicit,
                vec![],
                target(),
                None,
                CREATED,
            )
            .unwrap();
        let runtime = NexusRuntime::new(
            Arc::new(Mutex::new(engine)),
            Arc::new(SqliteStore::open(&dir.0.join("store.db")).unwrap()),
            Arc::new(Mutex::new(config)),
            HeuristicJevClassifier,
            Worker {
                behavior,
                calls: AtomicUsize::new(0),
            },
        )
        .unwrap();
        let cli = dir.0.join("worker-bin/codex");
        fs::write(&cli, "#!/bin/sh\necho ran >> \"$0.log\"\necho done\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            runtime,
            ticket,
            dir,
        }
    }

    fn policy(&self, policy: BudgetPolicy) {
        self.runtime
            .store
            .set_budget_policy(Some(&policy), CREATED)
            .unwrap();
    }

    async fn drain(&mut self) -> usize {
        let mut summary = RuntimeTickSummary::default();
        self.runtime
            .drain_effects(&mut summary, &Utc::now().to_rfc3339())
            .await
            .unwrap();
        summary.launched_assignments
    }

    fn calls(&self) -> usize {
        self.runtime.llm.calls.load(Ordering::Relaxed)
    }

    fn debits(&self) -> Vec<(String, String, u32)> {
        let conn = rusqlite::Connection::open(self.dir.0.join("store.db")).unwrap();
        conn.prepare("SELECT kind, target_json, credits FROM execution_debits ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                let target: ExecutionTarget =
                    serde_json::from_str(&row.get::<_, String>(1)?).unwrap();
                Ok((row.get(0)?, target.harness.as_str().to_owned(), row.get(2)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn assert_hold(&self, reason: &str) {
        assert_eq!(self.runtime.slots.active_count(), 0);
        let state = self.runtime.store.load_engine_state().unwrap().unwrap();
        assert!(state.effects.is_empty());
        let ticket = &state.tickets[&self.ticket];
        assert!(ticket.is_open());
        let assignment = ticket.latest_assignment().unwrap();
        assert_eq!(assignment.status, AssignmentStatus::Ended);
        let report = assignment.latest_report.as_ref().unwrap();
        assert_eq!(report.status, ReportStatus::Waiting);
        assert!(report.summary.contains(reason), "{}", report.summary);
        assert!(report.question.as_ref().unwrap().contains("Settings"));
        assert_eq!(state.outbox.len(), ticket.channels.len());
    }

    async fn request(&self, path: &str, update: Option<Value>) -> (StatusCode, Value) {
        let router = build_http_router(SharedAppState {
            engine: self.runtime.engine.clone(),
            store: self.runtime.store.clone(),
            config: self.runtime.config.clone(),
        });
        let request = match update {
            Some(payload) => Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(payload.to_string())),
            None => Request::get(path).body(Body::empty()),
        }
        .unwrap();
        let response = router.oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }
}

#[tokio::test]
async fn fallback_requires_second_reservation() {
    for (cap, allowed) in [(6, false), (7, true)] {
        let mut f = Fixture::new(Behavior::Fail, false);
        f.policy(BudgetPolicy {
            ticket_credit_cap: Some(cap),
            target_weights: [("pi-native".into(), 2), ("codex".into(), 5)].into(),
            ..Default::default()
        });
        assert_eq!(f.drain().await, 1);
        assert_eq!(f.calls(), 1);
        let log = f.dir.0.join("worker-bin/codex.log");
        let mut debits = vec![("launch".into(), "pi-native".into(), 2)];
        if allowed {
            assert_eq!(fs::read_to_string(log).unwrap(), "ran\n");
            debits.push(("fallback".into(), "codex".into(), 5));
        } else {
            assert!(!log.exists());
            f.assert_hold("codex fallback");
            assert_eq!(f.drain().await, 0);
            f.assert_hold("Ticket credit cap");
        }
        assert_eq!(f.debits(), debits);
    }
}

#[tokio::test]
async fn denied_issue_fallback_keeps_the_original_target_and_never_continues() {
    let mut f = Fixture::new(Behavior::Fail, true);
    f.runtime.config.lock().unwrap().proactive_rules[0].default_target = Some(ExecutionTarget {
        harness: HarnessKind::Codex,
        ..target()
    });
    f.policy(BudgetPolicy {
        ticket_credit_cap: Some(2),
        target_weights: [("codex:mock/test".into(), 2)].into(),
        ..Default::default()
    });
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.drain().await, 0);
    f.assert_hold("codex fallback");
    assert_eq!(f.calls(), 1);
    assert_eq!(f.debits(), [("launch".into(), "pi-native".into(), 1)]);
    assert!(!f.dir.0.join("worker-bin/codex.log").exists());
    let engine = f.runtime.engine.lock().unwrap();
    let ticket = &engine.state.tickets[&f.ticket];
    assert_eq!(ticket.assignments.len(), 1);
    assert_eq!(ticket.current_target(), target());
}

#[tokio::test]
async fn direct_cli_and_repository_alias_use_the_same_daily_allocation() {
    let mut f = Fixture::new(Behavior::Wait, false);
    let checkout = f.dir.0.join("repo");
    {
        let mut cfg = f.runtime.config.lock().unwrap();
        cfg.repositories.insert(REPO.into(), checkout.clone());
        cfg.repositories.insert("widget".into(), checkout);
        let mut engine = f.runtime.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.ticket).unwrap();
        ticket.repo = Some("widget".into());
        ticket.latest_assignment_mut().unwrap().target.harness = HarnessKind::Codex;
    }
    f.policy(BudgetPolicy {
        repo_daily_cap: Some(3),
        target_weights: [("codex".into(), 3)].into(),
        ..Default::default()
    });
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls(), 0);
    assert_eq!(f.debits(), [("launch".into(), "codex".into(), 3)]);
    assert_eq!(
        fs::read_to_string(f.dir.0.join("worker-bin/codex.log")).unwrap(),
        "ran\n"
    );
    assert!(matches!(
        reserve(&f.runtime.store, "another", REPO, Utc::now()),
        Reservation::Denied { reason } if reason.contains("Repository daily")
    ));
}

#[tokio::test]
async fn rejected_checkout_is_free() {
    let mut f = Fixture::new(Behavior::Wait, true);
    f.runtime.config.lock().unwrap().repositories.clear();
    f.policy(BudgetPolicy::default());
    assert_eq!(f.drain().await, 0);
    assert_eq!(f.runtime.slots.active_count(), 0);
    assert_eq!(f.calls(), 0);
    assert!(f.debits().is_empty());
    let state = f.runtime.store.load_engine_state().unwrap().unwrap();
    let assignment = state.tickets[&f.ticket].latest_assignment().unwrap();
    assert_eq!(
        assignment.latest_report.as_ref().unwrap().status,
        ReportStatus::Blocked
    );
}

#[tokio::test]
async fn slot_requeue_is_free() {
    let mut f = Fixture::new(Behavior::Wait, false);
    f.policy(BudgetPolicy {
        max_attempts: Some(1),
        ..Default::default()
    });
    assert!(
        f.runtime
            .slots
            .try_acquire("other", LaunchPriority::General)
    );
    assert_eq!(f.drain().await, 0);
    assert!(f.debits().is_empty());
    assert_eq!(f.calls(), 0);
    assert_eq!(f.runtime.engine.lock().unwrap().state.effects.len(), 1);
    f.runtime.slots.release("other");
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls(), 1);
    assert_eq!(f.debits().len(), 1);
    assert_eq!(f.runtime.slots.active_count(), 0);
}

#[tokio::test]
async fn retry_limit_blocks_automatic_continuation() {
    let mut f = Fixture::new(Behavior::Unpublished, true);
    f.policy(BudgetPolicy {
        max_attempts: Some(1),
        ..Default::default()
    });
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.drain().await, 0);
    f.assert_hold("attempt limit");
    assert_eq!(f.calls(), 1);
    assert_eq!(f.debits().len(), 1);
    let engine = f.runtime.engine.lock().unwrap();
    let assignments = &engine.state.tickets[&f.ticket].assignments;
    assert_eq!(assignments.len(), 2);
    assert!(assignments[1].automatic_continuation);
}

#[tokio::test]
async fn continuation_charges_its_own_attempt() {
    let mut f = Fixture::new(Behavior::Unpublished, true);
    f.policy(BudgetPolicy {
        max_attempts: Some(2),
        ..Default::default()
    });
    assert_eq!(f.drain().await, 2);
    assert_eq!(f.calls(), 2);
    assert_eq!(
        f.debits(),
        [
            ("launch".into(), "pi-native".into(), 1),
            ("continuation".into(), "pi-native".into(), 1)
        ]
    );
}

#[tokio::test]
async fn disabled_policy_preserves_existing_behavior() {
    let mut f = Fixture::new(Behavior::Loop, false);
    assert_eq!(f.runtime.store.budget_policy().unwrap(), None);
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls(), 28);
    assert!(f.debits().is_empty());
    let mut fallback = Fixture::new(Behavior::Fail, false);
    assert_eq!(fallback.drain().await, 1);
    assert!(fallback.dir.0.join("worker-bin/codex.log").exists());
    assert!(fallback.debits().is_empty());
}

#[tokio::test]
async fn age_limit_produces_one_hold_and_preserves_unread_followups() {
    let mut f = Fixture::new(Behavior::Wait, false);
    f.policy(BudgetPolicy {
        max_ticket_age_seconds: Some(10),
        ..Default::default()
    });
    {
        let mut engine = f.runtime.engine.lock().unwrap();
        engine.state.tickets.get_mut(&f.ticket).unwrap().created_at =
            (Utc::now() - chrono::Duration::seconds(11)).to_rfc3339();
        let mut reply = engine.state.triggers["origin"].clone();
        reply.id = "follow-up".into();
        reply.external_id = reply.id.clone();
        engine.receive_trigger(reply, AdmissionStrength::Explicit);
    }
    assert_eq!(f.drain().await, 0);
    assert_eq!(f.drain().await, 0);
    f.assert_hold("age limit");
    assert_eq!(f.calls(), 0);
    assert!(f.debits().is_empty());
    let (_, response) = f.request(USAGE, None).await;
    assert_eq!(response["breakers"][0]["ticket_id"], f.ticket);
    assert!(
        response["breakers"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("age limit")
    );
    f.policy(BudgetPolicy::default());
    assert_eq!(f.drain().await, 0);
    {
        let mut engine = f.runtime.engine.lock().unwrap();
        let inputs = &engine.state.tickets[&f.ticket].inputs;
        assert_eq!(inputs.len(), 2);
        assert!(inputs.iter().all(|input| !input.read_by_worker));
        let mut reply = engine.state.triggers["origin"].clone();
        reply.id = "resume".into();
        reply.external_id = reply.id.clone();
        engine.receive_trigger(reply, AdmissionStrength::Explicit);
    }
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.request(USAGE, None).await.1["breakers"], json!([]));
}

#[tokio::test]
async fn policy_api_validates_and_applies_new_limits_at_launch() {
    let mut f = Fixture::new(Behavior::Loop, false);
    assert_eq!(
        f.request(SETTINGS, None).await.1,
        json!({"ok":true, "policy":null})
    );
    let (status, saved) = f
        .request(
            SETTINGS,
            Some(json!({"policy":{
                "native_max_turns": 2, "target_weights": {"pi-native":4}, "global_daily_cap": 5
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["policy"]["native_max_turns"], 2);
    for bad in [
        json!({}),
        json!([null]),
        json!({"policy":[]}),
        json!({"policy":{"max_attemps":1}}),
        json!({"policy":{"target_weights":{"pi-native":0}}}),
        json!({"policy":{"target_weights":{"unrecognized":2}}}),
        json!({"policy":{"target_weights":{"codex:mock/test:typo":2}}}),
        json!({"policy":{"native_max_turns":0}}),
        json!({"policy":{"max_attempts":0}}),
        json!({"policy":{"max_ticket_age_seconds":-1}}),
        json!({"policy":{"global_daily_cap":1.5}}),
    ] {
        let (status, body) = f.request(SETTINGS, Some(bad)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["ok"], false);
    }
    assert_eq!(f.request(SETTINGS, None).await.1, saved);
    assert_eq!(f.drain().await, 1);
    assert_eq!(f.calls(), 2);
    let (status, body) = f.request(USAGE, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["unit"], "estimated_credits");
    let usage = &body["usage"];
    assert_eq!(usage["global"], json!({"used":4, "cap":5, "remaining":1}));
    assert_eq!(usage["repositories"][0]["repo"], REPO);
    assert_eq!(usage["top_tickets"][0]["ticket_id"], f.ticket);
    assert_eq!(usage["top_tickets"][0]["attempts"], 1);
    assert_eq!(body["breakers"], json!([]));
    let (status, result) = f.request(SETTINGS, Some(json!({"policy":null}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result, json!({"ok":true,"policy":null}));
    assert_eq!(f.runtime.store.budget_policy().unwrap(), None);
    assert_eq!(f.debits().len(), 1);
}

#[tokio::test]
async fn failed_issue_checkpoint_rolls_back_its_debit() {
    let mut f = Fixture::new(Behavior::Wait, true);
    f.policy(BudgetPolicy::default());
    let conn = rusqlite::Connection::open(f.dir.0.join("store.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_running BEFORE INSERT ON engine_state
         WHEN NEW.state_json LIKE '%\"status\":\"running\"%'
         BEGIN SELECT RAISE(ABORT, 'checkpoint unavailable'); END;",
    )
    .unwrap();
    assert_eq!(f.drain().await, 0);
    f.assert_hold("Cannot verify available credits");
    assert!(f.debits().is_empty());
    assert_eq!(f.calls(), 0);
}

#[tokio::test]
async fn failed_update_keeps_the_previous_budget_active() {
    let mut f = Fixture::new(Behavior::Wait, false);
    let policy = BudgetPolicy {
        global_daily_cap: Some(0),
        ..Default::default()
    };
    f.policy(policy.clone());
    let conn = rusqlite::Connection::open(f.dir.0.join("store.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_update BEFORE UPDATE ON runtime_settings
         BEGIN SELECT RAISE(ABORT, 'settings unavailable'); END;",
    )
    .unwrap();
    let (status, response) = f.request(SETTINGS, Some(json!({"policy":null}))).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(response["ok"], false);
    assert_eq!(f.runtime.store.budget_policy().unwrap(), Some(policy));
    assert_eq!(f.drain().await, 0);
    f.assert_hold("Global daily");
    assert!(f.debits().is_empty());
    assert_eq!(f.calls(), 0);
}

#[tokio::test]
async fn unavailable_ledger_fails_closed_and_releases_slot() {
    let mut f = Fixture::new(Behavior::Wait, false);
    f.policy(BudgetPolicy::default());
    let conn = rusqlite::Connection::open(f.dir.0.join("store.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_debit BEFORE INSERT ON execution_debits
         BEGIN SELECT RAISE(ABORT, 'debit unavailable'); END;",
    )
    .unwrap();
    assert_eq!(f.drain().await, 0);
    f.assert_hold("Cannot verify available credits");
    assert!(f.debits().is_empty());
    assert_eq!(f.calls(), 0);
}
