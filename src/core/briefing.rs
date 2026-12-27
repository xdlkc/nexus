//! A compact index into an overview snapshot. Read receipts belong to the
//! browser. Only a confirmed answer or follow-up changes a ticket.
use super::engine::{Engine, has_unread_human_input};
use super::model::{
    AssignmentStatus, EffectKind, ReportStatus, Ticket, TicketInput, TicketInputKind, TicketStage,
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
    pub can_follow_up: bool,
    pub can_annotate: bool,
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
        let idle = assignment
            .is_some_and(|a| a.status == AssignmentStatus::Ended && !a.interrupted_by_restart)
            && !has_unread_human_input(self);
        let can_answer = kind == Question && idle;
        let can_follow_up = idle
            && !matches!(kind, Question | DeliveryError)
            && self.delivery_error.is_none()
            && assignment.is_some_and(|a| a.ticket_id == self.id)
            && self.subscriptions.contains(&self.origin_thread_key)
            && report.is_some_and(|r| !r.summary.trim().is_empty());
        let can_annotate = can_follow_up
            && matches!(kind, Review | Merged | Completed)
            && report.is_some_and(|r| {
                r.status == ReportStatus::Ready
                    && r.question.as_deref().is_none_or(|q| q.trim().is_empty())
            });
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
            can_follow_up,
            can_annotate,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AnswerError {
    #[error("工单不存在")]
    NotFound,
    #[error("请填写 1 到 4000 个字符，并提供简报版本")]
    Invalid,
    #[error("简报已变化或无法续办，请刷新后查看最新进展")]
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplyKind {
    Answer,
    FollowUp,
    VisualReview,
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
        self.reply_to_brief(id, revision, ReplyKind::Answer, answer, now)
    }

    /// Confirmed text only. The selected passage and any private discussion
    /// have no representation in the durable input or the worker's context.
    pub(crate) fn reply_to_brief(
        &mut self,
        id: &str,
        revision: &str,
        reply: ReplyKind,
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
        let input_id = match reply {
            ReplyKind::Answer => format!("answer:{id}:{revision}"),
            ReplyKind::FollowUp => format!("follow-up:{id}:{revision}"),
            ReplyKind::VisualReview => format!("follow-up:visual:{id}:{revision}"),
        };
        if let Some(input) = ticket.inputs.iter().find(|i| i.id == input_id) {
            return match (reply, &input.kind) {
                (
                    ReplyKind::Answer,
                    TicketInputKind::QuestionAnswer {
                        answer: original, ..
                    },
                ) if answer == original => Ok(false),
                (
                    ReplyKind::FollowUp | ReplyKind::VisualReview,
                    TicketInputKind::RouterNote { text },
                ) if answer == text => Ok(false),
                _ => Err(AnswerError::Stale),
            };
        }
        let item = ticket
            .brief_item()
            .filter(|item| item.revision == revision)
            .ok_or(AnswerError::Stale)?;
        let kind = match reply {
            ReplyKind::Answer if item.can_answer => {
                let previous = ticket.latest_assignment().ok_or(AnswerError::Stale)?;
                let question = previous
                    .latest_report
                    .as_ref()
                    .and_then(|r| r.question.clone())
                    .ok_or(AnswerError::Stale)?;
                TicketInputKind::QuestionAnswer {
                    assignment_id: previous.id.clone(),
                    question,
                    answer: answer.to_owned(),
                }
            }
            ReplyKind::FollowUp | ReplyKind::VisualReview if item.can_follow_up => {
                if reply == ReplyKind::VisualReview && !item.can_annotate {
                    return Err(AnswerError::Stale);
                }
                if ticket.mandate.policy_version != self.state.policy_version {
                    return Err(AnswerError::Stale);
                }
                ticket.ended = None;
                TicketInputKind::RouterNote {
                    text: answer.to_owned(),
                }
            }
            _ => return Err(AnswerError::Stale),
        };
        ticket.inputs.push(TicketInput {
            id: input_id,
            kind,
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
