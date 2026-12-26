//! Resolve citations from the index sent with this review. Keep the original
//! criterion text and evidence, even if GitHub changes while the model runs.

use crate::core::model::{
    CriterionAssessment, CriterionStatus, ReviewCitation, ReviewRecord, ReviewVerdict,
};
use crate::sop::evidence::{CheckOutcome, CheckResult, EvidenceBundle};
use serde::de::{IgnoredAny, IntoDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const INSTRUCTIONS: &str = r#"
Also include a fourth key "criteria", an array containing exactly one object per review_index.criteria entry. Each row must match this example.
{"criterion_id":1,"status":"supported","reason":"Short, specific explanation","evidence_ids":["F1","C1"]}
Use the numeric criterion_id, even when text repeats. Use only IDs from review_index.files and review_index.checks. Keep each reason to 500 characters or fewer.
"supported" requires a changed file or a check with outcome success and detail SUCCESS. SKIPPED and NEUTRAL cannot establish support. Cite concrete counterevidence for "contradicted". Use "unknown" for insufficient evidence and explain what a human must verify. Only unknown may have an empty evidence_ids array."#;

#[derive(Serialize)]
struct Criterion {
    criterion_id: usize,
    text: String,
}

#[derive(Serialize)]
pub(super) struct Index<'a> {
    criteria: Vec<Criterion>,
    files: BTreeMap<String, &'a str>,
    checks: BTreeMap<String, &'a CheckResult>,
}

// Keep coverage failures separate from the decision so that a malformed
// assessment can never lower a valid block to a flag.
#[derive(Default, Deserialize)]
#[serde(untagged)]
pub(super) enum Submission {
    Rows(Vec<Row>),
    Invalid(IgnoredAny),
    #[default]
    #[serde(skip)]
    Absent,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Row {
    Assessment {
        criterion_id: usize,
        #[serde(deserialize_with = "read_status")]
        status: CriterionStatus,
        reason: String,
        evidence_ids: Vec<String>,
    },
    Invalid(IgnoredAny),
}

// Serde also accepts externally tagged objects such as {"supported":null}
// for unit variants. The reviewer must supply a literal status string.
fn read_status<'de, D: Deserializer<'de>>(input: D) -> Result<CriterionStatus, D::Error> {
    CriterionStatus::deserialize(String::deserialize(input)?.into_deserializer())
}

impl<'a> Index<'a> {
    pub(super) fn new(criteria: &[String], bundle: &'a EvidenceBundle) -> Self {
        Self {
            criteria: criteria
                .iter()
                .enumerate()
                .map(|(i, text)| Criterion {
                    criterion_id: i + 1,
                    text: text.clone(),
                })
                .collect(),
            files: bundle
                .changed_files
                .paths
                .iter()
                .enumerate()
                .map(|(i, path)| (format!("F{}", i + 1), path.as_str()))
                .collect(),
            checks: bundle
                .checks
                .items
                .iter()
                .enumerate()
                .map(|(i, check)| (format!("C{}", i + 1), check))
                .collect(),
        }
    }

    fn resolve(
        &self,
        ids: &[String],
        status: CriterionStatus,
        row: &mut CriterionAssessment,
    ) -> Result<(), &'static str> {
        let mut supports = false;
        let mut citations = Vec::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            if let Some(path) = self.files.get(id) {
                supports = true;
                citations.push(ReviewCitation::File {
                    id: id.clone(),
                    path: (*path).to_owned(),
                });
            } else if let Some(check) = self.checks.get(id) {
                // SOP rollups also accept SKIPPED and NEUTRAL.
                supports |= check.outcome == CheckOutcome::Success && check.detail == "SUCCESS";
                citations.push(ReviewCitation::Check {
                    id: id.clone(),
                    name: check.name.clone(),
                    detail: check.detail.clone(),
                });
            } else {
                return Err("The citation was not in this review packet.");
            }
        }
        row.citations = citations;
        match status {
            CriterionStatus::Supported if !supports => {
                Err("No changed file or explicitly successful check was cited.")
            }
            CriterionStatus::Contradicted if row.citations.is_empty() => {
                Err("The contradiction was not documented with evidence.")
            }
            _ => Ok(()),
        }
    }

    pub(super) fn apply(self, submission: Submission, record: &mut ReviewRecord) {
        use CriterionStatus::*;
        let mut rows: Vec<_> = self
            .criteria
            .iter()
            .map(|criterion| CriterionAssessment {
                criterion_id: criterion.criterion_id,
                text: criterion.text.clone(),
                status: Unknown,
                reason: "The reviewer did not assess this criterion.".into(),
                citations: Vec::new(),
            })
            .collect();
        let mut seen = BTreeSet::new();
        let mut invalid = rows.is_empty();
        if let Submission::Rows(submitted) = submission {
            for item in submitted {
                let Row::Assessment {
                    criterion_id,
                    status,
                    reason,
                    evidence_ids,
                } = item
                else {
                    invalid = true;
                    continue;
                };
                let Some(row) = criterion_id.checked_sub(1).and_then(|i| rows.get_mut(i)) else {
                    invalid = true;
                    continue;
                };
                if !seen.insert(criterion_id) {
                    row.status = Unknown;
                    row.citations.clear();
                    row.reason = "The reviewer returned duplicate assessments.".into();
                    invalid = true;
                } else if reason.trim().is_empty() || reason.chars().count() > 500 {
                    row.reason = "The reviewer did not give a valid short reason.".into();
                    invalid = true;
                } else if let Err(problem) = self.resolve(&evidence_ids, status, row) {
                    row.reason = problem.into();
                    invalid = true;
                } else {
                    row.status = status;
                    row.reason = reason;
                }
            }
        }
        invalid |= seen.len() != rows.len();
        if invalid && !record.incomplete {
            record.incomplete = true;
            record
                .rationale
                .insert_str(0, "Invalid or missing acceptance criterion assessments. ");
        }
        if rows.iter().any(|row| row.status == Contradicted) {
            record.verdict = ReviewVerdict::Block;
        } else if record.verdict == ReviewVerdict::Approve
            && (invalid || rows.iter().any(|row| row.status == Unknown))
        {
            record.verdict = ReviewVerdict::Flag;
        }
        record.criteria = rows;
    }
}
