//! A compact index into an overview snapshot. Read receipts belong to the
//! browser. Only an explicit answer changes a ticket.
use super::engine::{Engine, has_unread_human_input};
use super::model::{
    AssignmentStatus, EffectKind, Ticket, TicketInput, TicketInputKind, TicketStage,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefKind {
    Question,
    DeliveryError,
    Blocked,
    Review,
    Completed,
    Merged,
    Closed,
}

#[derive(Debug, Serialize)]
pub struct BriefItem {
    pub kind: BriefKind,
    pub at: String,
    pub revision: String,
    pub can_answer: bool,
}

impl Ticket {
    /// Ignore intermediate progress, acknowledgements and unrelated thread
    /// traffic. A new report or a PR closing changes the read position.
    pub fn brief_item(&self) -> Option<BriefItem> {
        use BriefKind::*;
        let assignment = self.latest_assignment();
        let report = assignment.and_then(|a| a.latest_report.as_ref());
        let (kind, at) = if let Some(end) = &self.ended {
            if end.by_person_stop {
                return None;
            }
            let kind = match end.outcome.as_str() {
                "merged" | "closed" | "completed" => {
                    // The last PR event alone can't prove that *all* PRs merged.
                    let prs: Vec<_> = self
                        .follows
                        .iter()
                        .filter(|f| f.own && f.thread_key.starts_with("github:pr:"))
                        .map(|f| f.closed.as_ref().map(|c| c.outcome.as_str()))
                        .collect();
                    if prs.contains(&Some("closed")) {
                        Closed
                    } else if !prs.is_empty() && prs.iter().all(|&s| s == Some("merged")) {
                        Merged
                    } else {
                        Completed
                    }
                }
                _ => return None,
            };
            (kind, &end.at)
        } else {
            let kind = match self.stage() {
                TicketStage::PersonDelivery => DeliveryError,
                TicketStage::PersonAnswer => Question,
                TicketStage::PersonBlockedFailed => Blocked,
                TicketStage::PersonReview => Review,
                _ => return None,
            };
            (kind, report.map(|r| &r.at).unwrap_or(&self.created_at))
        };
        let can_answer = kind == Question
            && assignment
                .is_some_and(|a| a.status == AssignmentStatus::Ended && !a.interrupted_by_restart)
            && !has_unread_human_input(self);
        // Compute this before the HTTP layer infers any presentation-only PRs.
        let version = serde_json::to_vec(&(
            &self.id,
            &self.created_at,
            assignment.map(|a| &a.id),
            report,
            &self.delivery_error,
            &self.ended,
            &kind,
            can_answer,
        ))
        .expect("serializable ticket data");
        let revision = Sha256::digest(version)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Some(BriefItem {
            kind,
            at: at.clone(),
            revision,
            can_answer,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AnswerError {
    #[error("工单不存在")]
    NotFound,
    #[error("请填写 1 到 4000 个字符的答复，并提供问题版本")]
    Invalid,
    #[error("问题已更新或已被回答，请刷新后查看最新进展")]
    Stale,
}

impl Engine {
    /// One answer per question, even after a restart or lost HTTP response.
    /// Never fan out into the originating thread or grant a release approval.
    pub fn answer_question(
        &mut self,
        id: &str,
        revision: &str,
        answer: &str,
        now: &str,
    ) -> Result<bool, AnswerError> {
        let answer = answer.trim();
        if revision.len() != 64
            || !revision.bytes().all(|c| c.is_ascii_hexdigit())
            || answer.is_empty()
            || answer.chars().count() > 4000
        {
            return Err(AnswerError::Invalid);
        }
        let ticket = self
            .state
            .tickets
            .get_mut(id)
            .ok_or(AnswerError::NotFound)?;
        let input_id = format!("answer:{id}:{revision}");
        if let Some(input) = ticket.inputs.iter().find(|i| i.id == input_id) {
            return match &input.kind {
                TicketInputKind::QuestionAnswer {
                    answer: original, ..
                } if answer == original => Ok(false),
                _ => Err(AnswerError::Stale),
            };
        }
        if !ticket
            .brief_item()
            .is_some_and(|item| item.can_answer && item.revision == revision)
        {
            return Err(AnswerError::Stale);
        }
        let previous = ticket.latest_assignment().ok_or(AnswerError::Stale)?;
        let question = previous
            .latest_report
            .as_ref()
            .and_then(|r| r.question.clone())
            .ok_or(AnswerError::Stale)?;
        ticket.inputs.push(TicketInput {
            id: input_id,
            kind: TicketInputKind::QuestionAnswer {
                assignment_id: previous.id.clone(),
                question,
                answer: answer.to_owned(),
            },
            from_person: true,
            read_by_worker: false,
            handed_back_reason: None,
            at: now.to_owned(),
        });
        let assignment_id = ticket.push_pending_assignment(&self.state.worktree_root, now);
        self.enqueue_effect(
            format!("launch:{id}"),
            EffectKind::LaunchAssignment {
                ticket_id: id.to_owned(),
                assignment_id,
            },
            now,
        );
        Ok(true)
    }
}
