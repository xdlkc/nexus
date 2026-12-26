//! Human decisions for Nexus-managed tag creation. Only the daemon can advance
//! the request, under the engine lock and in the same snapshot as its outbox.
use super::github::{valid_sha, valid_tag};
use crate::adapters::traits::LITERAL_USER_TEXT;
use crate::config::NexusConfig;
use crate::core::engine::Engine;
use crate::core::model::{ChannelAddress, OutboxPurpose, SourceKindId, Trigger};
use anyhow::{Result, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRiskPolicy {
    #[serde(default)]
    pub protected_commands: Vec<String>,
    #[serde(default)]
    pub protected_path_prefixes: Vec<String>,
    pub authorized_reviewers: Vec<String>,
    #[serde(default)]
    pub destination: Option<ApprovalDestination>,
    #[serde(default = "default_ttl")]
    pub ttl_minutes: u16,
}

fn default_ttl() -> u16 {
    60
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum ApprovalDestination {
    Feishu { chat_id: String },
    Dingtalk { chat_id: String },
}

impl ApprovalDestination {
    fn address(&self, cfg: &NexusConfig) -> ChannelAddress {
        let (source_kind, source_id, chat_id) = match self {
            Self::Feishu { chat_id } => (SourceKindId::Feishu, &cfg.feishu.source_id, chat_id),
            Self::Dingtalk { chat_id } => {
                (SourceKindId::Dingtalk, &cfg.dingtalk.source_id, chat_id)
            }
        };
        ChannelAddress::GenericIm {
            source_id: source_id.clone(),
            source_kind,
            conversation_id: chat_id.clone(),
            thread_id: None,
        }
    }
}

impl ReleaseRiskPolicy {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.protected_commands.iter().all(|c| c == "push-tag")
                && !(self.protected_commands.is_empty() && self.protected_path_prefixes.is_empty()),
            "a release rule must protect push-tag or a path prefix"
        );
        for prefix in &self.protected_path_prefixes {
            ensure!(
                !prefix.is_empty()
                    && prefix.trim() == prefix
                    && !prefix.starts_with('/')
                    && !prefix.contains(char::is_control)
                    && !prefix.contains('\\')
                    && !prefix.split('/').any(|s| matches!(s, "." | ".."))
                    && !prefix.contains("//"),
                "protected paths must be repository-relative prefixes"
            );
        }
        ensure!(
            (1..=1440).contains(&self.ttl_minutes),
            "approval TTL must be 1–1440 minutes"
        );
        if let Some(
            ApprovalDestination::Feishu { chat_id } | ApprovalDestination::Dingtalk { chat_id },
        ) = &self.destination
        {
            ensure!(!chat_id.trim().is_empty(), "missing approval chat");
        }
        ensure!(
            !self.authorized_reviewers.is_empty(),
            "missing release reviewers"
        );
        for reviewer in &self.authorized_reviewers {
            ensure!(
                reviewer.split_once(':').is_some_and(|(kind, id)| {
                    !id.is_empty()
                        && !id.contains(char::is_whitespace)
                        && matches!(
                            (kind, &self.destination),
                            ("web", _)
                                | ("feishu", Some(ApprovalDestination::Feishu { .. }))
                                | ("dingtalk", Some(ApprovalDestination::Dingtalk { .. }))
                        )
                }),
                "release reviewers must be web identities or match the approval destination"
            );
        }
        Ok(())
    }

    // Derive the same explanations on both sides of the loopback boundary.
    // Only policy text, never PR-controlled filenames, goes into the IM notice.
    pub(crate) fn risk_reasons(&self, evidence: Option<&PathEvidence>) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.protected_commands.iter().any(|c| c == "push-tag") {
            reasons.push("Protected command push-tag".into());
        }
        if !self.protected_path_prefixes.is_empty() {
            if evidence.is_none_or(|e| e.incomplete || e.paths.is_empty()) {
                reasons.push("Incomplete PR file list".into());
            }
            if let Some(evidence) = evidence {
                for prefix in &self.protected_path_prefixes {
                    if evidence.paths.iter().any(|p| p.starts_with(prefix)) {
                        reasons.push(format!("Protected path prefix {prefix}"));
                    }
                }
            }
        }
        reasons
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PathEvidence {
    pub paths: Vec<String>,
    pub incomplete: bool,
}

/// The SOP can describe the release and its evidence, never a decision.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApprovalCheck {
    pub repo: String,
    pub pr: u64,
    pub tag: String,
    pub commit_oid: String,
    pub evidence: Option<PathEvidence>,
}

impl ApprovalCheck {
    pub(crate) fn valid(&self) -> bool {
        self.pr > 0
            && valid_tag(&self.tag)
            && valid_sha(&self.commit_oid)
            && super::Github::new("gh".into(), self.repo.clone()).is_ok()
    }

    pub(crate) fn matches(&self, request: &ApprovalRequest) -> bool {
        self.repo.eq_ignore_ascii_case(&request.repo)
            && self.pr == request.pr
            && self.tag == request.tag
            && self.commit_oid == request.commit_oid
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Consumed,
    Expired,
    Superseded,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Approve,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub repo: String,
    pub pr: u64,
    pub tag: String,
    pub commit_oid: String,
    pub risk_reasons: Vec<String>,
    pub status: ApprovalStatus,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub consumed_at: Option<DateTime<Utc>>,
    pub destination: Option<ChannelAddress>,
}

impl ApprovalRequest {
    pub(crate) fn expire(&mut self, now: DateTime<Utc>) {
        if self.expires_at <= now
            && matches!(
                self.status,
                ApprovalStatus::Pending | ApprovalStatus::Approved
            )
        {
            self.status = ApprovalStatus::Expired;
        }
    }

    pub(crate) fn decide(&mut self, actor: String, decision: Decision, now: DateTime<Utc>) -> bool {
        self.expire(now);
        if self.status != ApprovalStatus::Pending {
            return false;
        }
        self.status = match decision {
            Decision::Approve => ApprovalStatus::Approved,
            Decision::Reject => ApprovalStatus::Rejected,
        };
        self.decided_by = Some(actor);
        self.decided_at = Some(now);
        true
    }

    fn notice(&self) -> String {
        let reasons = self.risk_reasons.join(", ");
        let reason = if reasons.len() <= 80 {
            reasons.as_str()
        } else {
            "Review the risks in Nexus Inbox"
        };
        format!(
            "push-tag {repo} PR #{pr} {tag} @ {oid}\n{reason}. Expires {expiry}.\napprove {id}\nreject {id}",
            repo = self.repo,
            pr = self.pr,
            tag = self.tag,
            oid = self.commit_oid,
            expiry = self.expires_at.format("%Y-%m-%d %H:%M:%S UTC"),
            id = self.id,
        )
    }
}

/// Operates on a staged engine. The caller persists before releasing a consumed grant.
pub(crate) fn request_or_consume(
    engine: &mut Engine,
    cfg: &NexusConfig,
    policy: &ReleaseRiskPolicy,
    check: ApprovalCheck,
    reasons: Vec<String>,
    now: DateTime<Utc>,
) -> Result<ApprovalRequest> {
    use ApprovalStatus::*;
    let destination = policy.destination.as_ref().map(|d| d.address(cfg));
    let mut rejection = None;
    for request in engine
        .state
        .approvals
        .values_mut()
        .filter(|r| r.repo.eq_ignore_ascii_case(&check.repo) && r.tag == check.tag)
    {
        request.expire(now);
        if request.status == Rejected && check.matches(request) && now < request.expires_at {
            // Still invalidate any newer grant for a different commit, even
            // when the caller has gone back to a previously rejected target.
            rejection = Some(request.clone());
            continue;
        }
        if !matches!(request.status, Pending | Approved) {
            continue;
        }
        if !check.matches(request)
            || request.risk_reasons != reasons
            || request.destination != destination
            || (request.status == Approved
                && !request
                    .decided_by
                    .as_ref()
                    .is_some_and(|actor| policy.authorized_reviewers.contains(actor)))
        {
            request.status = Superseded;
            continue;
        }
        if request.status == Approved {
            request.status = Consumed;
            request.consumed_at = Some(now);
        }
        return Ok(request.clone());
    }
    if let Some(request) = rejection {
        return Ok(request);
    }

    // An old chat message must never be able to pre-authorize a future ID.
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("could not allocate approval ID"))?;
    let id = format!("apr-{:032x}", u128::from_be_bytes(nonce));
    let request = ApprovalRequest {
        id: id.clone(),
        repo: check.repo,
        pr: check.pr,
        tag: check.tag,
        commit_oid: check.commit_oid,
        risk_reasons: reasons,
        status: Pending,
        created_at: now,
        expires_at: now + TimeDelta::minutes(policy.ttl_minutes.into()),
        decided_by: None,
        decided_at: None,
        consumed_at: None,
        destination,
    };
    if let Some(channel) = &request.destination {
        engine
            .queue_outbox_message(
                None,
                channel.clone(),
                OutboxPurpose::Attention,
                &request.notice(),
                &now.to_rfc3339(),
            )
            .map_err(anyhow::Error::msg)?;
    }
    engine.state.approvals.insert(id, request.clone());
    Ok(request)
}

/// Only called at an adapter checkpoint. Even invalid or repeated decision
/// commands are control messages and must never become worker instructions.
pub(crate) fn intercept_poll(
    engine: &mut Engine,
    cfg: &NexusConfig,
    kind: SourceKindId,
    source_id: &str,
    trigger: &Trigger,
    now: DateTime<Utc>,
) -> bool {
    let Some((verb, id)) = trigger.text.split_once(' ') else {
        return false;
    };
    let decision = match verb {
        "approve" => Decision::Approve,
        "reject" => Decision::Reject,
        _ => return false,
    };
    if !id
        .strip_prefix("apr-")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return false;
    }
    let Some(request) = engine.state.approvals.get_mut(id) else {
        return true;
    };
    let Some(policy) = cfg.release_risk_policy(&request.repo) else {
        return true;
    };
    let Some(destination) = &policy.destination else {
        return true;
    };
    let (provider, chat_id) = match (&trigger.reply_channel, kind) {
        (
            Some(ChannelAddress::FeishuTopic {
                source_id: source,
                chat_id,
                ..
            }),
            SourceKindId::Feishu,
        ) if source == source_id && cfg.feishu.chat_ids.contains(chat_id) => ("feishu", chat_id),
        (
            Some(ChannelAddress::GenericIm {
                source_id: source,
                source_kind: SourceKindId::Dingtalk,
                conversation_id,
                ..
            }),
            SourceKindId::Dingtalk,
        ) if source == source_id && cfg.dingtalk.chat_ids.contains(conversation_id) => {
            ("dingtalk", conversation_id)
        }
        _ => return true,
    };
    let address = ChannelAddress::GenericIm {
        source_id: source_id.to_owned(),
        source_kind: kind,
        conversation_id: chat_id.clone(),
        thread_id: None,
    };
    let actor = format!("{provider}:{}", trigger.actor_id);
    if kind == trigger.source_kind
        && source_id == trigger.source_id
        && !trigger.actor_is_bot
        && trigger.inline_target.is_none()
        && trigger
            .meta
            .get(LITERAL_USER_TEXT)
            .and_then(|v| v.as_bool())
            == Some(true)
        && request.destination.as_ref() == Some(&address)
        && destination.address(cfg) == address
        && policy.authorized_reviewers.contains(&actor)
    {
        request.decide(actor, decision, now);
    }
    true
}
