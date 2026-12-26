//! Exercise the same GitHub, worker, review, SQLite and HTTP path as #28.
#[path = "support/review.rs"]
pub mod review;

use nexus::core::model::{
    CriterionStatus, OutboxPurpose, ReportStatus, ReviewRecord, ReviewVerdict,
};
use review::{Fixture, Mode};
use serde_json::{Value, json};

const FIRST: &str = "Handle a missing name.";
const SECOND: &str = "Exercise the fallback in CI.";

fn supported(id: usize, evidence: &[&str]) -> Value {
    json!({
        "criterion_id": id, "status": "supported", "reason": "The fallback is covered.",
        "evidence_ids": evidence
    })
}

fn fixture(rows: Value) -> Fixture {
    let mut f = Fixture::new(Mode::Approve);
    f.runtime.llm.criteria = Some(rows);
    {
        let mut engine = f.runtime.engine.lock().unwrap();
        let ticket = engine.state.tickets.get_mut(&f.runtime.llm.id).unwrap();
        ticket.approved_spec.as_mut().unwrap().acceptance_criteria =
            vec![FIRST.into(), SECOND.into()];
    }
    f.pr["statusCheckRollup"] = json!([
        {"name":"unit","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"},
        {"name":"optional","status":"COMPLETED","conclusion":"SKIPPED"},
        {"name":"report","status":"COMPLETED","conclusion":"NEUTRAL"}
    ]);
    f.publish();
    f
}

async fn reviewed(f: &mut Fixture, expected: ReportStatus) -> ReviewRecord {
    // Fixture::run reloads the persisted state from SQLite.
    let ticket = f.run().await;
    assert_eq!(f.runtime.llm.packets.lock().unwrap().len(), 1);
    assert_eq!(ticket.reviews.len(), 1);
    let assignment = ticket.latest_assignment().unwrap();
    assert_eq!(assignment.latest_report.as_ref().unwrap().status, expected);
    assert_eq!(
        f.messages(OutboxPurpose::Result).len(),
        usize::from(expected == ReportStatus::Ready)
    );
    assert_eq!(
        f.messages(OutboxPurpose::Attention).len(),
        usize::from(expected != ReportStatus::Ready)
    );
    ticket.reviews.into_iter().next().unwrap()
}

#[tokio::test]
async fn complete_matrix_releases_delivery() {
    // The response order must not determine which text a citation supports.
    let mut f = fixture(json!([supported(2, &["C1"]), supported(1, &["F1", "F1"])]));
    let review = reviewed(&mut f, ReportStatus::Ready).await;
    assert_eq!(review.verdict, ReviewVerdict::Approve);
    assert!(!review.incomplete);
    let packet = f.runtime.llm.packets.lock().unwrap()[0].clone();
    let index = &packet["review_index"];
    assert_eq!(
        index["criteria"],
        json!([
            {"criterion_id":1,"text":FIRST}, {"criterion_id":2,"text":SECOND}
        ])
    );
    assert_eq!(index["files"], json!({"F1":"widget.rs"}));
    assert_eq!(
        index["checks"]["C1"],
        packet["evidence"]["checks"]["items"][0]
    );
    assert_eq!(review.head_oid, packet["evidence"]["head_oid"]);
    assert_eq!(
        json!(review.criteria),
        json!([
            {"criterion_id":1,"text":FIRST,"status":"supported","reason":"The fallback is covered.",
             "citations":[{"kind":"file","id":"F1","path":"widget.rs"}]},
            {"criterion_id":2,"text":SECOND,"status":"supported","reason":"The fallback is covered.",
             "citations":[{"kind":"check","id":"C1","name":"CI / unit","detail":"SUCCESS"}]}
        ])
    );

    // A future refresh has a different C1. The review retains the original.
    f.pr["statusCheckRollup"] = json!([{"context":"rerun","state":"FAILURE"}]);
    f.publish();
    let refresh = f.request("evidence/refresh", Some(json!({}))).await;
    assert_eq!(refresh["bundle"]["checks"]["items"][0]["name"], "rerun");
    assert_eq!(refresh["reviews"], json!([review]));
    assert_eq!(
        f.request("evidence", None).await["reviews"],
        refresh["reviews"]
    );
    assert_eq!(f.runtime.llm.packets.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn missing_criterion_holds_approval() {
    let mut f = fixture(json!([supported(1, &["F1"])]));
    let review = reviewed(&mut f, ReportStatus::Waiting).await;
    assert_eq!(review.verdict, ReviewVerdict::Flag);
    assert!(review.incomplete);
    assert_eq!(review.criteria[0].status, CriterionStatus::Supported);
    let missing = &review.criteria[1];
    assert_eq!(missing.status, CriterionStatus::Unknown);
    assert_eq!(missing.text, SECOND);
    assert!(missing.citations.is_empty());
    let notice = &f.messages(OutboxPurpose::Attention)[0];
    assert!(notice.contains("Criterion #2") && notice.contains(SECOND));
    assert!(!notice.contains("Criterion #1"));
    assert_eq!(
        f.request("evidence", None).await["reviews"][0],
        json!(review)
    );
}

#[tokio::test]
async fn absent_matrix_cannot_release_an_approval_with_a_spec() {
    let mut f = fixture(json!([]));
    f.runtime.llm.criteria = None;
    let review = reviewed(&mut f, ReportStatus::Waiting).await;
    assert!(review.incomplete);
    assert_eq!(review.criteria.len(), 2);
    assert!(
        review
            .criteria
            .iter()
            .all(|row| row.status == CriterionStatus::Unknown)
    );
}

#[tokio::test]
async fn unknown_coverage_asks_the_human_what_remains_to_verify() {
    let mut f = fixture(json!([
        supported(1, &["F1"]),
        {"criterion_id":2,"status":"unknown","reason":"No fallback test ran.","evidence_ids":["C2"]}
    ]));
    let review = reviewed(&mut f, ReportStatus::Waiting).await;
    assert_eq!(review.verdict, ReviewVerdict::Flag);
    assert!(!review.incomplete);
    assert_eq!(review.criteria[1].status, CriterionStatus::Unknown);
    assert_eq!(json!(review.criteria[1].citations)[0]["detail"], "SKIPPED");
    assert!(f.messages(OutboxPurpose::Attention)[0].contains("No fallback test ran."));
}

#[tokio::test]
async fn invented_or_skipped_evidence_cannot_pass() {
    for ids in [
        &[][..],
        &["F2"],
        &["C1", "C999"],
        &["F01"],
        &["C2"],
        &["C3"],
    ] {
        let mut f = fixture(json!([supported(1, &["F1"]), supported(2, ids)]));
        let review = reviewed(&mut f, ReportStatus::Waiting).await;
        assert!(review.incomplete, "{ids:?}");
        assert_eq!(review.criteria[1].status, CriterionStatus::Unknown);
        assert!(!json!(review).to_string().contains("C999"));
    }
}

#[tokio::test]
async fn a_check_needs_an_explicit_success_in_this_packet() {
    for (check, expected) in [
        (
            json!({"context":"legacy","state":"SUCCESS"}),
            ReportStatus::Ready,
        ),
        (
            json!({"context":"legacy","state":"FAILURE"}),
            ReportStatus::Waiting,
        ),
        (
            json!({"name":"pending","status":"IN_PROGRESS"}),
            ReportStatus::Waiting,
        ),
        (
            json!({"name":"pending","status":"IN_PROGRESS","conclusion":"SUCCESS"}),
            ReportStatus::Waiting,
        ),
    ] {
        let mut f = fixture(json!([supported(1, &["F1"]), supported(2, &["C1"])]));
        f.pr["statusCheckRollup"] = json!([check]);
        f.publish();
        reviewed(&mut f, expected).await;
    }
}

#[tokio::test]
async fn contradiction_blocks_result_outbox() {
    let mut f = fixture(json!([
        {"criterion_id":1,"status":"contradicted","reason":"Empty names still panic.","evidence_ids":["F1"]},
        supported(2, &["C1"])
    ]));
    let review = reviewed(&mut f, ReportStatus::Blocked).await;
    assert_eq!(review.verdict, ReviewVerdict::Block);
    assert_eq!(review.criteria[0].status, CriterionStatus::Contradicted);
    let notice = &f.messages(OutboxPurpose::Attention)[0];
    assert!(
        notice.contains("Criterion #1 (contradicted)")
            && notice.contains("Empty names still panic.")
    );
    assert!(f.messages(OutboxPurpose::Result).is_empty());
}

#[tokio::test]
async fn a_documented_contradiction_outweighs_a_missing_row_and_a_flag() {
    let mut f = fixture(json!([{
        "criterion_id":2,"status":"contradicted","reason":"The fallback test failed.","evidence_ids":["C1"]
    }]));
    f.runtime.llm.mode = Mode::Flag;
    f.pr["statusCheckRollup"] =
        json!([{"name":"fallback","status":"COMPLETED","conclusion":"FAILURE"}]);
    f.publish();
    let review = reviewed(&mut f, ReportStatus::Blocked).await;
    assert!(review.incomplete);
    assert_eq!(review.verdict, ReviewVerdict::Block);
    assert_eq!(review.criteria[0].status, CriterionStatus::Unknown);
    assert_eq!(json!(review.criteria[1].citations)[0]["detail"], "FAILURE");
}

#[tokio::test]
async fn duplicate_extra_and_malformed_rows_cannot_authorize_delivery() {
    let a = supported(1, &["F1"]);
    let b = supported(2, &["C1"]);
    for rows in [
        json!([a, b, a]),
        json!([a, b, supported(3, &["C1"])]),
        json!([a, supported(0, &["F1"])]),
        json!([a, [2, "supported", "Tests pass", ["C1"]]]),
        json!([a, {"criterion_id":2,"status":"supported","reason":"OK","evidence_ids":["F1"],"text":"Forged"}]),
        json!([a, {"criterion_id":2,"status":{"supported":null},"reason":"OK","evidence_ids":["F1"]}]),
        json!([a, {"criterion_id":2,"status":"supported","reason":" ","evidence_ids":["C1"]}]),
        json!([a, {"criterion_id":2,"status":"contradicted","reason":"No test","evidence_ids":[]}]),
        json!([a, {"criterion_id":2,"status":"unknown","reason":"Missing","evidence_ids":["C99"]}]),
    ] {
        let mut f = fixture(rows);
        let review = reviewed(&mut f, ReportStatus::Waiting).await;
        assert!(review.incomplete);
        assert_eq!(review.criteria.len(), 2);
    }
}

#[tokio::test]
async fn stricter_reviewer_decisions_survive_complete_or_invalid_coverage() {
    let mut f = fixture(json!([supported(1, &["F1"]), supported(2, &["C1"])]));
    f.runtime.llm.mode = Mode::Flag;
    assert_eq!(
        reviewed(&mut f, ReportStatus::Waiting).await.verdict,
        ReviewVerdict::Flag
    );
    drop(f);

    for rows in [
        None,
        Some(json!("invalid")),
        Some(json!([supported(1, &["F2"])])),
    ] {
        let mut f = fixture(json!([]));
        f.runtime.llm.criteria = rows;
        f.runtime.llm.mode = Mode::Block;
        let review = reviewed(&mut f, ReportStatus::Blocked).await;
        assert!(review.incomplete);
        assert_eq!(review.verdict, ReviewVerdict::Block);
        assert!(f.messages(OutboxPurpose::Attention)[0].contains("Handle empty names"));
    }
}

#[tokio::test]
async fn no_spec_keeps_the_original_packet_and_reloads_a_legacy_verdict() {
    let mut f = Fixture::new(Mode::Approve);
    f.runtime
        .engine
        .lock()
        .unwrap()
        .state
        .tickets
        .get_mut(&f.runtime.llm.id)
        .unwrap()
        .approved_spec = None;
    f.runtime.llm.criteria = None;
    let review = reviewed(&mut f, ReportStatus::Ready).await;
    assert!(
        f.runtime.llm.packets.lock().unwrap()[0]
            .get("review_index")
            .is_none()
    );
    let legacy = json!(review);
    assert!(legacy.get("criteria").is_none());
    assert_eq!(
        serde_json::from_value::<ReviewRecord>(legacy).unwrap(),
        review
    );
    assert!(review.criteria.is_empty());
}
