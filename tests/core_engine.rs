use nexus::core::engine::{Engine, IntakeDisposition};
use nexus::core::model::{
    AdmissionStrength, AssignmentStatus, ChannelAddress, EffectKind, ExecutionTarget, HarnessKind,
    OutboxPurpose, ReportStatus, SourceKindId, TaskKind, ThinkEffort, TicketStage, Trigger,
};
use nexus::core::recall::RecallCaller;
use std::collections::BTreeMap;

fn make_feishu_trigger(id: &str, ext: &str, thread: &str, text: &str, addressed: bool) -> Trigger {
    Trigger {
        id: id.to_owned(),
        source_id: "feishu-main".to_owned(),
        source_kind: SourceKindId::Feishu,
        external_id: ext.to_owned(),
        thread_key: thread.to_owned(),
        actor_id: "ou_alice".to_owned(),
        actor_is_bot: false,
        addressed_agent: addressed,
        text: text.to_owned(),
        reply_to_trigger_id: None,
        inline_target: None,
        reply_channel: Some(ChannelAddress::FeishuTopic {
            source_id: "feishu-main".to_owned(),
            chat_id: "oc_chat_1".to_owned(),
            root_message_id: thread.to_owned(),
            reply_to_message_id: ext.to_owned(),
        }),
        at: "2026-11-03T01:00:00Z".to_owned(),
        meta: BTreeMap::new(),
    }
}

const PR_THREAD: &str = "github:pr:acme/widget#42";
const MERGE_TIME: &str = "2026-11-03T01:05:00Z";

fn ready_ticket_with_pr() -> (Engine, String) {
    let mut engine = Engine::new("/tmp/nexus-worktrees");
    let origin = make_feishu_trigger("origin", "100", "feishu:topic:100", "Fix retries", true);
    engine.receive_trigger(origin, AdmissionStrength::Explicit);
    let ticket_id = engine
        .accept_ticket(
            "origin",
            "Fix retries",
            Some("acme/widget".to_owned()),
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            "2026-11-03T01:00:00Z",
        )
        .unwrap();
    engine
        .record_worker_report(
            &ticket_id,
            ReportStatus::Ready,
            "Opened PR #42",
            None,
            Some(PR_THREAD.to_owned()),
            None,
            "2026-11-03T01:04:00Z",
        )
        .unwrap();
    engine.state.effects.clear();
    (engine, ticket_id)
}

fn pr_comment(id: &str, text: &str) -> Trigger {
    Trigger {
        id: id.to_owned(),
        source_id: "github".to_owned(),
        source_kind: SourceKindId::Github,
        external_id: id.to_owned(),
        thread_key: PR_THREAD.to_owned(),
        actor_id: "reviewer".to_owned(),
        actor_is_bot: false,
        addressed_agent: false,
        text: text.to_owned(),
        reply_to_trigger_id: None,
        inline_target: None,
        reply_channel: Some(ChannelAddress::GithubIssueComment {
            source_id: "github".to_owned(),
            repo: "acme/widget".to_owned(),
            number: 42,
        }),
        at: MERGE_TIME.to_owned(),
        meta: BTreeMap::new(),
    }
}

fn pull_end_notices(engine: &Engine) -> usize {
    engine
        .state
        .outbox
        .values()
        .filter(|msg| msg.purpose == OutboxPurpose::PullEndNotice)
        .count()
}

#[test]
fn merge_preserves_unread_human_followup() {
    let (mut engine, ticket_id) = ready_ticket_with_pr();
    let original_id = engine.state.tickets[&ticket_id].inputs[0].id.clone();
    engine.receive_trigger(
        pr_comment("review", "How many retries are allowed?"),
        AdmissionStrength::Inferred,
    );
    let ticket = &engine.state.tickets[&ticket_id];
    let reply_id = ticket.inputs.last().unwrap().id.clone();
    let pending = ticket.latest_assignment().unwrap().clone();
    assert_eq!(pending.status, AssignmentStatus::Pending);

    for _ in 0..2 {
        engine.thread_closed(PR_THREAD, "merged", MERGE_TIME);
        let ticket = &engine.state.tickets[&ticket_id];
        let closed = &ticket.follows[0].closed;
        assert_eq!(closed.as_ref().unwrap().outcome, "merged");
        assert_eq!(closed, &engine.state.threads[PR_THREAD].closed_outcome);
        assert!(ticket.is_open());
        assert_eq!(ticket.latest_assignment(), Some(&pending));
        assert!(engine.state.effects.iter().any(|effect| matches!(
            &effect.kind,
            EffectKind::LaunchAssignment { assignment_id, .. } if assignment_id == &pending.id
        )));
        assert_eq!(pull_end_notices(&engine), 0);
    }

    let report_ready = |engine: &mut Engine, input_id| {
        engine
            .record_worker_report_for_inputs(
                &ticket_id,
                ReportStatus::Ready,
                "Checked retry limits",
                None,
                None,
                None,
                Some(&[input_id].into()),
                MERGE_TIME,
            )
            .unwrap();
    };
    report_ready(&mut engine, original_id);
    let ticket = &engine.state.tickets[&ticket_id];
    assert!(ticket.is_open());
    assert!(ticket.is_subscribed_unread_input(ticket.inputs.last().unwrap()));
    assert_eq!(pull_end_notices(&engine), 0);

    report_ready(&mut engine, reply_id);
    let ticket = &engine.state.tickets[&ticket_id];
    assert!(ticket.inputs.last().unwrap().read_by_worker);
    assert_eq!(ticket.ended.as_ref().unwrap().outcome, "completed");
}

#[test]
fn merge_ignores_non_actionable_inputs() {
    let (mut engine, ticket_id) = ready_ticket_with_pr();
    let mut bot = pr_comment("ci", "Checks passed");
    bot.actor_is_bot = true;
    engine.receive_trigger(bot, AdmissionStrength::Inferred);
    engine.receive_trigger(
        pr_comment("unrelated", "Tag a release too"),
        AdmissionStrength::Inferred,
    );
    assert!(
        engine
            .handback_trigger(&ticket_id, "unrelated", "Separate task", MERGE_TIME)
            .unwrap()
    );

    let context = "feishu:topic:context";
    engine.receive_trigger(
        make_feishu_trigger("topic", "200", context, "Release notes", true),
        AdmissionStrength::Explicit,
    );
    let thread = engine.state.threads.get_mut(context).unwrap();
    thread.context_only_tickets.insert(ticket_id.clone());
    let ticket = engine.state.tickets.get_mut(&ticket_id).unwrap();
    ticket.context_subscriptions.insert(context.to_owned());
    engine.receive_trigger(
        make_feishu_trigger("context", "201", context, "Release is planned", false),
        AdmissionStrength::Inferred,
    );
    let inputs = &engine.state.tickets[&ticket_id].inputs;
    assert_eq!(
        inputs.iter().filter(|input| !input.read_by_worker).count(),
        3
    );

    for _ in 0..2 {
        engine.thread_closed(PR_THREAD, "merged", MERGE_TIME);
        let ticket = &engine.state.tickets[&ticket_id];
        assert_eq!(ticket.ended.as_ref().unwrap().outcome, "merged");
        assert_eq!(pull_end_notices(&engine), 1);
    }
}

#[test]
fn a_waiting_worker_report_does_not_authorize_a_release_on_merge() {
    let mut engine = Engine::new("/tmp/nexus-worktrees");
    let origin = make_feishu_trigger(
        "release-boundary", "550", "feishu:test:550", "Fix a problem", true,
    );
    engine.receive_trigger(origin, AdmissionStrength::Explicit);
    let now = "2026-11-19T08:00:00Z";
    let ticket = engine.accept_ticket(
        "release-boundary", "Fix a problem", Some("acme/widget".to_owned()),
        AdmissionStrength::Explicit, vec![], nexus::core::model::TaskKind::QuickCode.default_target(),
        None, now,
    ).unwrap();
    engine.record_worker_report(
        &ticket, ReportStatus::Waiting, "Waiting for review", None,
        Some("github:pr:acme/widget#14".to_owned()), None, now,
    ).unwrap();
    engine.state.effects.clear();
    engine.thread_closed("github:pr:acme/widget#14", "merged", now);
    assert_eq!(engine.state.tickets[&ticket].ended.as_ref().unwrap().outcome, "merged");
    assert!(!engine.state.effects.iter().any(|effect| matches!(effect.kind,
        nexus::core::model::EffectKind::LaunchAssignment { .. })));
}

#[test]
fn m_to_n_subscription_fanout_and_human_wakeup() {
    let mut engine = Engine::new("/tmp/nexus-worktrees");

    // 1. First trigger enters Router candidate batch
    let t1 = make_feishu_trigger(
        "trig-1",
        "om_1001",
        "feishu:topic:root-1",
        "@nexus investigate memory leak in parser",
        true,
    );
    let outcome = engine.receive_trigger(t1, AdmissionStrength::Explicit);
    assert_eq!(
        outcome,
        IntakeDisposition::QueuedForEval {
            thread_key: "feishu:topic:root-1".to_owned(),
            batch_size: 1,
        }
    );

    // 2. Router accepts ticket on thread feishu:topic:root-1
    let ticket_id = engine
        .accept_ticket(
            "trig-1",
            "Investigate parser memory leak",
            Some("nexus".to_owned()),
            AdmissionStrength::Explicit,
            vec![],
            ExecutionTarget {
                harness: HarnessKind::PiNative,
                provider: "anthropic".to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
                think_effort: ThinkEffort::Medium,
            },
            Some("Looking into the parser memory leak now."),
            "2026-11-03T01:00:05Z",
        )
        .expect("accept ticket");

    // 3. Worker reports Waiting (blocked on repro question)
    engine
        .record_worker_report(
            &ticket_id,
            ReportStatus::Waiting,
            "Asked Alice which input file triggers the leak.",
            Some("Could you share the sample input file size and format?".to_owned()),
            None,
            None,
            "2026-11-03T01:01:00Z",
        )
        .expect("worker report");

    assert_eq!(
        engine.state.tickets[&ticket_id].stage(),
        TicketStage::PersonAnswer
    );
    assert_eq!(engine.state.outbox.len(), 2); // Ack + Attention question

    // 4. Human replies in the same Feishu topic WITHOUT @mentioning the bot.
    // Because the thread is subscribed by ticket_id, it bypasses Router eval and wakes the ticket!
    let t2 = make_feishu_trigger(
        "trig-2",
        "om_1002",
        "feishu:topic:root-1",
        "It happens on 50MB CSV files with UTF-8 BOM.",
        false,
    );
    let outcome2 = engine.receive_trigger(t2, AdmissionStrength::Inferred);
    assert_eq!(
        outcome2,
        IntakeDisposition::FannedOutToTickets {
            ticket_ids: vec![ticket_id.clone()],
        }
    );
    assert_eq!(
        engine.state.tickets[&ticket_id].stage(),
        TicketStage::WorkingQueued
    );
    assert_eq!(engine.state.tickets[&ticket_id].assignments.len(), 2);
}

#[test]
fn mid_ticket_cross_harness_switch_creates_handoff_input() {
    let mut engine = Engine::new("/tmp/nexus-worktrees");
    let t1 = make_feishu_trigger(
        "trig-1",
        "om_2001",
        "feishu:topic:root-2",
        "@nexus fix lock contention in dispatcher",
        true,
    );
    engine.receive_trigger(t1, AdmissionStrength::Explicit);

    let ticket_id = engine
        .accept_ticket(
            "trig-1",
            "Fix lock contention",
            Some("nexus".to_owned()),
            AdmissionStrength::Explicit,
            vec![],
            ExecutionTarget {
                harness: HarnessKind::ClaudeCode,
                provider: "anthropic".to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
                think_effort: ThinkEffort::Medium,
            },
            None,
            "2026-11-03T01:10:00Z",
        )
        .unwrap();

    // Switch to Codex xhigh with a git diff snapshot
    let new_assignment_id = engine
        .switch_execution_target(
            &ticket_id,
            ExecutionTarget {
                harness: HarnessKind::Codex,
                provider: "openai-codex".to_owned(),
                model: "gpt-5.6-sol".to_owned(),
                think_effort: ThinkEffort::Xhigh,
            },
            "Escalating deep lock ordering analysis to Codex xhigh",
            "M src/workers/dispatcher.rs (+14 -5)",
            "2026-11-03T01:15:00Z",
        )
        .unwrap();

    let ticket = &engine.state.tickets[&ticket_id];
    assert_eq!(ticket.assignments.len(), 2);
    assert_eq!(ticket.assignments[1].id, new_assignment_id);
    assert_eq!(ticket.current_target().harness, HarnessKind::Codex);
    assert_eq!(ticket.current_target().think_effort, ThinkEffort::Xhigh);
    assert_eq!(
        ticket.assignments[0].worktree_dir,
        ticket.assignments[1].worktree_dir
    );
}

#[test]
fn handback_and_pr_merge_auto_completion_and_recall_permissions() {
    let mut engine = Engine::new("/tmp/nexus-worktrees");

    let t1 = make_feishu_trigger(
        "trig-1",
        "om_3001",
        "feishu:topic:root-3",
        "@nexus add retry header to webhook client",
        true,
    );
    engine.receive_trigger(t1, AdmissionStrength::Explicit);

    let ticket1_id = engine
        .accept_ticket(
            "trig-1",
            "Webhook retry header",
            Some("nexus".to_owned()),
            AdmissionStrength::Explicit,
            vec![],
            ExecutionTarget {
                harness: HarnessKind::PiNative,
                provider: "anthropic".to_owned(),
                model: "claude-sonnet-4-6".to_owned(),
                think_effort: ThinkEffort::Medium,
            },
            None,
            "2026-11-03T01:20:00Z",
        )
        .unwrap();

    // Worker reports Ready with a PR -> Ticket enters PersonReview waiting for PR merge
    engine
        .record_worker_report(
            &ticket1_id,
            ReportStatus::Ready,
            "Opened PR #42 adding X-Retry-Count header.",
            None,
            Some("github:pr:owner/nexus#42".to_owned()),
            Some("https://github.com/owner/nexus/pull/42".to_owned()),
            "2026-11-03T01:25:00Z",
        )
        .unwrap();

    assert_eq!(
        engine.state.tickets[&ticket1_id].stage(),
        TicketStage::PersonReview
    );
    assert!(engine.state.tickets[&ticket1_id].is_open());

    // Unrelated message lands in feishu:topic:root-3 -> delivered to ticket1, then Worker hands it back
    let t_unrelated = make_feishu_trigger(
        "trig-unrelated",
        "om_3002",
        "feishu:topic:root-3",
        "By the way, we also need a new release tag for v0.2.0",
        false,
    );
    engine.receive_trigger(t_unrelated, AdmissionStrength::Inferred);
    let handed_back = engine
        .handback_trigger(
            &ticket1_id,
            "trig-unrelated",
            "Release tagging is unrelated to webhook retry header",
            "2026-11-03T01:26:00Z",
        )
        .unwrap();
    assert!(handed_back);
    assert!(
        engine.state.threads["feishu:topic:root-3"]
            .queued_trigger_ids
            .contains(&"trig-unrelated".to_owned())
    );

    // Worker recall permission check: ticket1 can read its own ticket and subscribed thread,
    // but cannot read another ticket (`ticket/tkt-other`) or router decisions (`decision/dec-2`).
    assert!(
        engine
            .read_recall_resource(
                &RecallCaller::Worker {
                    ticket_id: ticket1_id.clone()
                },
                &format!("ticket/{ticket1_id}"),
            )
            .is_ok()
    );
    assert!(
        engine
            .read_recall_resource(
                &RecallCaller::Worker {
                    ticket_id: ticket1_id.clone()
                },
                "ticket/tkt-other",
            )
            .is_err()
    );
    assert!(
        engine
            .read_recall_resource(
                &RecallCaller::Worker {
                    ticket_id: ticket1_id.clone()
                },
                "decision/dec-2",
            )
            .is_err()
    );

    // Outbox word limit check: >100 words rejected on Feishu
    let over_100_words = (0..105)
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let channel = ChannelAddress::FeishuTopic {
        source_id: "feishu-main".to_owned(),
        chat_id: "oc_chat_1".to_owned(),
        root_message_id: "feishu:topic:root-3".to_owned(),
        reply_to_message_id: "om_3001".to_owned(),
    };
    assert!(
        engine
            .queue_outbox_message(
                Some(ticket1_id.clone()),
                channel,
                OutboxPurpose::Result,
                &over_100_words,
                "2026-11-03T01:27:00Z"
            )
            .is_err()
    );

    // PR #42 merges -> thread_closed automatically completes ticket1
    engine.thread_closed(
        "github:pr:owner/nexus#42",
        "merged",
        "2026-11-03T01:30:00Z",
    );
    assert!(!engine.state.tickets[&ticket1_id].is_open());
    assert_eq!(
        engine.state.tickets[&ticket1_id]
            .ended
            .as_ref()
            .unwrap()
            .outcome,
        "merged"
    );
}
