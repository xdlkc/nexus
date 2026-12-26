#[path = "support/review.rs"]
mod review;

use nexus::core::model::{OutboxPurpose, ReportStatus, ReviewVerdict, Ticket, TicketStage};
use review::{Fixture, Mode, TASK, URL, advance};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn approved_review_releases_ready_result() {
    let mut f = Fixture::new(Mode::Approve);
    let ticket = f.run().await;
    let assignment = ticket.latest_assignment().unwrap();
    assert!(assignment.pending_report.is_none());
    assert_eq!(
        assignment.latest_report.as_ref().unwrap().status,
        ReportStatus::Ready
    );
    assert_eq!(ticket.follows[0].thread_key, "github:pr:example/widget#8");
    let results = f.messages(OutboxPurpose::Result);
    assert_eq!(results, vec![format!("Verified by worker\n\nPR: {URL}")]);
    assert!(f.messages(OutboxPurpose::Attention).is_empty());
    assert_eq!(ticket.reviews.len(), 1);
    let review = &ticket.reviews[0];
    assert_eq!(review.verdict, ReviewVerdict::Approve);
    assert_eq!(review.assignment_id, assignment.id);
    assert_eq!(review.head_oid, f.pr["headRefOid"]);
    assert_eq!(review.provider, "local");
    assert_eq!(review.model, "independent");
    assert!(!review.incomplete);
    chrono::DateTime::parse_from_rfc3339(&review.at).unwrap();
    let data = f.request("evidence", None).await;
    assert_eq!(data["reviews"], json!(ticket.reviews));
    assert_eq!(data["bundle"]["head_oid"], review.head_oid);
    assert_eq!(data["local_head_oid"], review.head_oid);
    let packets = f.runtime.llm.packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    let packet = &packets[0];
    assert_eq!(packet["original_task"], TASK);
    assert_eq!(
        packet["approved_spec"]["acceptance_criteria"],
        json!(["No panic"])
    );
    assert!(
        packet["diff"]
            .as_str()
            .unwrap()
            .contains("+let name = widget.name.unwrap_or_default();")
    );
    assert_eq!(packet["evidence"], data["bundle"]);
    assert_eq!(packet["evidence"]["checks"]["outcome"], "success");
    assert!(
        fs::read_to_string(f.root.join("mock-gh.log"))
            .unwrap()
            .lines()
            .all(|line| matches!(
                line,
                "pr list" | "pr view" | "api repos/example/widget/issues/7/comments"
            ))
    );
}

#[tokio::test]
async fn blocked_review_suppresses_result_outbox() {
    let mut f = Fixture::new(Mode::Block);
    let ticket = f.run().await;
    assert_eq!(ticket.assignments.len(), 1);
    assert_eq!(ticket.stage(), TicketStage::PersonBlockedFailed);
    assert_eq!(
        ticket
            .latest_assignment()
            .unwrap()
            .latest_report
            .as_ref()
            .unwrap()
            .status,
        ReportStatus::Blocked
    );
    assert_eq!(ticket.reviews[0].verdict, ReviewVerdict::Block);
    assert!(f.messages(OutboxPurpose::Result).is_empty());
    assert!(f.messages(OutboxPurpose::Attention)[0].contains("widget.rs:1 — Handle empty names"));

    // Send this finding through the same validated, human-authored rework route.
    let diff = f.request("diff", None).await;
    let finding = &json!(ticket.reviews[0].findings)[0];
    f.request(
        "rework",
        Some(json!({
            "assignment_id":diff["assignment_id"],"revision":diff["revision"],
            "request_id":"rework-1","path":finding["path"],"new_line":finding["new_line"],
            "comment":finding["comment"],
        })),
    )
    .await;
    let next = f.request("evidence", None).await;
    assert!(next["bundle"].is_null());
    assert_ne!(next["assignment_id"], ticket.reviews[0].assignment_id);
    assert_eq!(next["reviews"], json!(ticket.reviews));

    f.pr["headRefOid"] = json!(advance(&f.dir));
    f.publish();
    f.runtime.llm.mode = Mode::Approve;
    let reworked = f.run().await;
    assert_eq!(reworked.reviews.len(), 2);
    assert_ne!(reworked.reviews[0].head_oid, reworked.reviews[1].head_oid);
    assert_eq!(reworked.reviews[1].verdict, ReviewVerdict::Approve);
    assert_eq!(f.messages(OutboxPurpose::Result).len(), 1);
    assert_eq!(
        f.request("evidence/refresh", Some(json!({}))).await["reviews"],
        json!(reworked.reviews)
    );
    assert!(
        f.runtime.llm.packets.lock().unwrap()[1]["human_follow_ups"]
            .to_string()
            .contains("Handle empty names")
    );
}

#[tokio::test]
async fn reviewer_timeout_requires_attention() {
    let mut f = Fixture::new(Mode::Timeout);
    let ticket = f.run().await;
    assert_eq!(ticket.stage(), TicketStage::PersonAnswer);
    assert_eq!(
        ticket
            .latest_assignment()
            .unwrap()
            .latest_report
            .as_ref()
            .unwrap()
            .status,
        ReportStatus::Waiting
    );
    assert!(f.messages(OutboxPurpose::Result).is_empty());
    assert!(f.messages(OutboxPurpose::Attention)[0].contains("timed out"));
    assert_eq!(f.runtime.llm.packets.lock().unwrap().len(), 1);
    assert!(ticket.reviews[0].incomplete);
}

#[tokio::test]
async fn flags_and_invalid_decisions_are_held_for_a_person() {
    for (mode, expected) in [
        (Mode::Flag, "Confirm the fallback"),
        (Mode::Invalid, "invalid decision"),
        (Mode::ToolCall, "invalid decision"),
        (Mode::Unavailable, "unavailable"),
    ] {
        let mut f = Fixture::new(mode);
        let ticket = f.run().await;
        assert_eq!(ticket.stage(), TicketStage::PersonAnswer);
        assert_eq!(ticket.reviews[0].verdict, ReviewVerdict::Flag);
        assert_eq!(ticket.reviews[0].incomplete, mode != Mode::Flag);
        let message = &f.messages(OutboxPurpose::Attention)[0];
        assert!(message.contains(expected));
        assert!(!message.contains("untrusted override"));
        assert!(!message.contains("private provider response"));
        assert!(f.messages(OutboxPurpose::Result).is_empty());
    }
}

#[tokio::test]
async fn replaced_assignment_discards_late_verdict() {
    let mut f = Fixture::new(Mode::Replace);
    let ticket = f.run().await;
    assert_eq!(ticket.assignments.len(), 2);
    assert!(ticket.reviews.is_empty() && ticket.follows.is_empty());
    assert!(ticket.latest_assignment().unwrap().latest_report.is_none());
    assert!(ticket.inputs.iter().all(|i| !i.read_by_worker));
    assert!(f.messages(OutboxPurpose::Result).is_empty());
    assert!(f.messages(OutboxPurpose::Attention).is_empty());
    assert!(
        f.runtime
            .store
            .get_setting(&format!(
                "evidence/{}/{}",
                ticket.id, ticket.assignments[0].id
            ))
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn changed_commit_cannot_inherit_the_verdict() {
    for mode in [Mode::ChangeCommit, Mode::ChangeRemote, Mode::AdvanceBoth] {
        let mut f = Fixture::new(mode);
        let ticket = f.run().await;
        assert!(ticket.reviews.is_empty());
        assert_eq!(ticket.stage(), TicketStage::PersonAnswer);
        assert!(f.messages(OutboxPurpose::Result).is_empty());
        assert_eq!(f.runtime.llm.packets.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn late_callback_and_newer_evidence_cannot_be_overwritten_by_approval() {
    for mode in [Mode::LateReport, Mode::Refresh, Mode::RefreshOtherCommit] {
        let mut f = Fixture::new(mode);
        let ticket = f.run().await;
        let same = mode == Mode::Refresh;
        assert_eq!(ticket.reviews.len(), usize::from(same));
        assert_eq!(f.messages(OutboxPurpose::Result).len(), usize::from(same));
        if !same {
            assert_eq!(ticket.stage(), TicketStage::PersonAnswer);
        }
        if mode != Mode::LateReport {
            let data = f.request("evidence", None).await;
            assert_eq!(data["bundle"]["collected_at"], "2099-01-01T00:00:00Z");
            assert_eq!(data["stale"], !same);
        }
    }
}

#[tokio::test]
async fn read_only_issue_skips_review() {
    let mut f = Fixture::new(Mode::ReadOnly);
    let ticket = f.run().await;
    assert!(!ticket.is_open());
    assert!(ticket.reviews.is_empty());
    assert_eq!(
        f.messages(OutboxPurpose::Result),
        vec!["Already documented."]
    );
    assert!(f.runtime.llm.packets.lock().unwrap().is_empty());
    assert!(
        !fs::read_to_string(f.root.join("mock-gh.log"))
            .unwrap()
            .contains("pr ")
    );
}

#[tokio::test]
async fn unverified_evidence_and_oversized_packets_hold_without_review() {
    for oversized in [false, true] {
        let mut f = Fixture::new(Mode::Approve);
        if oversized {
            f.runtime
                .engine
                .lock()
                .unwrap()
                .state
                .triggers
                .get_mut("issue")
                .unwrap()
                .text = "很长".repeat(30_000);
        } else {
            f.pr["headRefOid"] = json!(f.pr["baseRefOid"]);
            fs::write(f.root.join("mock-gh.view"), f.pr.to_string()).unwrap();
        }
        let ticket = f.run().await;
        assert!(ticket.reviews.is_empty());
        assert_eq!(ticket.stage(), TicketStage::PersonAnswer);
        assert!(f.runtime.llm.packets.lock().unwrap().is_empty());
        assert!(f.messages(OutboxPurpose::Result).is_empty());
    }
}

#[tokio::test]
async fn old_config_and_tickets_default_to_no_review() {
    let mut f = Fixture::new(Mode::Approve);
    let mut old = serde_json::to_value(&*f.runtime.config.lock().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("reviewer");
    *f.runtime.config.lock().unwrap() = serde_json::from_value(old).unwrap();
    let ticket = f.run().await;
    assert_eq!(f.messages(OutboxPurpose::Result).len(), 1);
    assert!(f.runtime.llm.packets.lock().unwrap().is_empty());
    let mut value = serde_json::to_value(&ticket).unwrap();
    value.as_object_mut().unwrap().remove("reviews");
    assert_eq!(serde_json::from_value::<Ticket>(value).unwrap(), ticket);
}
