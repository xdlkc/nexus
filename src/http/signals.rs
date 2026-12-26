//! Management console review of Jev Observe signals.

use super::{SharedAppState, write_failure};
use crate::config::NexusConfig;
use crate::core::engine::{Engine, EngineState};
use crate::core::model::{AcceptMode, ChannelAddress, SourceKindId};
use crate::core::signals::{Signal, SignalStatus, SpecBrief};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Resolution {
    Approve {
        #[serde(default)]
        repo: String,
        #[serde(default)]
        spec: SpecBrief,
        #[serde(default)]
        assumptions_confirmed: bool,
    },
    Dismiss,
}

fn check_source(
    signal: &Signal,
    state: &EngineState,
    cfg: &NexusConfig,
) -> Result<(), &'static str> {
    let source_id = match signal.source_kind {
        SourceKindId::Feishu => &cfg.feishu.source_id,
        SourceKindId::Dingtalk => &cfg.dingtalk.source_id,
        SourceKindId::Github => &cfg.github.source_id,
        _ => &signal.source_id,
    };
    if cfg.accept_mode == AcceptMode::Off || source_id != &signal.source_id {
        return Err("信号来源已停用");
    }
    // A configured adapter can outlive an individual chat or watched repo.
    // Addressless inputs still go through the actor/bot gate below.
    for id in &signal.trigger_ids {
        let trigger = signal
            .message(state, id)
            .ok_or("原始消息不存在或来源已变更")?;
        let allowed = match &trigger.reply_channel {
            Some(ChannelAddress::FeishuTopic {
                source_id, chat_id, ..
            }) => {
                signal.source_kind == SourceKindId::Feishu
                    && source_id == &signal.source_id
                    && (cfg.feishu.chat_ids.contains(chat_id)
                        || (cfg.feishu.chat_ids.is_empty() && cfg.feishu.bot_open_id.is_some()))
            }
            Some(ChannelAddress::GenericIm {
                source_id,
                source_kind,
                conversation_id,
                ..
            }) => {
                *source_kind == signal.source_kind
                    && source_id == &signal.source_id
                    && (*source_kind != SourceKindId::Dingtalk
                        || cfg.dingtalk.chat_ids.contains(conversation_id))
            }
            Some(
                ChannelAddress::GithubIssueComment {
                    source_id, repo, ..
                }
                | ChannelAddress::GithubReviewReply {
                    source_id, repo, ..
                },
            ) => {
                signal.source_kind == SourceKindId::Github
                    && source_id == &signal.source_id
                    && signal.source_repo() == Some(repo)
                    && cfg.github.repos.contains(repo)
            }
            Some(ChannelAddress::GwsGmailDraft { source_id, .. }) => {
                signal.source_kind == SourceKindId::Gws && source_id == &signal.source_id
            }
            None => true,
        };
        if !allowed {
            return Err("原始会话不在当前来源的接收范围内");
        }
    }
    if !cfg
        .proactive_rules
        .iter()
        .any(|rule| rule.enabled && signal.matched_rule_ids.contains(&rule.id))
    {
        return Err("原始主动规则已停用");
    }
    Ok(())
}

#[derive(Serialize)]
pub(super) struct SignalList {
    signals: Vec<Value>,
    repositories: Vec<String>,
    default_repo: Option<String>,
}

pub(super) async fn list(State(app): State<SharedAppState>) -> Json<SignalList> {
    let cfg = app.config.lock().unwrap().clone();
    let policy = cfg.admission_policy();
    let engine = app.engine.lock().unwrap();
    let state = &engine.state;
    let mut signals: Vec<_> = state.signals.values().collect();
    signals.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let rows: Vec<_> = signals
        .into_iter()
        .map(|signal| {
            let mut row = json!(signal);
            row["source_repo"] = json!(signal.source_repo());
            let conversation: Vec<_> = signal
                .trigger_ids
                .iter()
                .filter_map(|id| signal.message(state, id))
                .map(|t| json!({"id": t.id, "actor_id": t.actor_id, "at": t.at, "text": t.text}))
                .collect();
            row["conversation"] = Value::Array(conversation);
            match &signal.status {
                SignalStatus::Pending => {
                    row["blocked_reason"] = json!(
                        check_source(signal, state, &cfg)
                            .and_then(|_| signal.check_admission(state, &policy))
                            .err()
                    );
                }
                SignalStatus::Approved { ticket_id, .. } => {
                    if let Some(ticket) = state.tickets.get(ticket_id) {
                        row["repo"] = json!(ticket.repo);
                        row["spec"] = json!(ticket.approved_spec);
                    }
                }
                SignalStatus::Dismissed { .. } => {}
            }
            row
        })
        .collect();
    Json(SignalList {
        signals: rows,
        repositories: cfg.repositories.into_keys().collect(),
        default_repo: cfg.default_repo,
    })
}

pub(super) async fn resolve(
    State(app): State<SharedAppState>,
    Path(id): Path<String>,
    Json(action): Json<Resolution>,
) -> (StatusCode, Json<Value>) {
    let reject = |status, error: &str| (status, Json(json!({"ok": false, "error": error})));
    let success = |ticket_id: Option<&str>| {
        (
            StatusCode::OK,
            Json(json!({"ok": true, "decision_id": id, "ticket_id": ticket_id})),
        )
    };
    let mut engine = app.engine.lock().unwrap();
    let Some(signal) = engine.state.signals.get(&id) else {
        return reject(StatusCode::NOT_FOUND, "没有此决策对应的信号");
    };
    // Replays never change the reviewed brief, even if configuration or the
    // conversation has since changed. Opposite resolutions are conflicts.
    match (&signal.status, &action) {
        (SignalStatus::Approved { ticket_id, .. }, Resolution::Approve { .. }) => {
            return success(Some(ticket_id));
        }
        (SignalStatus::Dismissed { .. }, Resolution::Dismiss) => return success(None),
        (SignalStatus::Pending, _) => {}
        _ => return reject(StatusCode::CONFLICT, "信号已经处理，无法更改决议"),
    }
    let now = chrono::Utc::now().to_rfc3339();
    let mut staged = Engine::from_state(engine.state.clone());
    let ticket_id = match action {
        Resolution::Dismiss => {
            staged.state.signals.get_mut(&id).unwrap().status = SignalStatus::Dismissed {
                resolved_at: now.clone(),
            };
            None
        }
        Resolution::Approve {
            repo,
            spec,
            assumptions_confirmed,
        } => {
            // Polling may be holding config while waiting for the engine. Avoid
            // lock inversion and never authorize using a stale policy snapshot.
            let Ok(cfg) = app.config.try_lock() else {
                return reject(StatusCode::SERVICE_UNAVAILABLE, "正在同步来源配置，请重试");
            };
            let repo = repo.trim();
            if repo.is_empty() || !cfg.repositories.contains_key(repo) {
                return reject(StatusCode::BAD_REQUEST, "请选择已配置的仓库");
            }
            if signal.source_repo().is_some_and(|source| source != repo) {
                return reject(StatusCode::BAD_REQUEST, "仓库必须与 GitHub 来源一致");
            }
            let spec = match spec.validate(assumptions_confirmed) {
                Ok(spec) => spec,
                Err(error) => return reject(StatusCode::BAD_REQUEST, error),
            };
            if let Err(error) = check_source(signal, &engine.state, &cfg) {
                return reject(StatusCode::CONFLICT, error);
            }
            match staged.approve_signal(&id, repo.to_owned(), spec, &cfg.admission_policy(), &now) {
                Ok(ticket_id) => Some(ticket_id),
                Err(error) => return reject(StatusCode::CONFLICT, &error),
            }
        }
    };
    if let Err(error) = app.store.save_engine_state(&staged.state, &now) {
        return write_failure("无法保存信号决议", error);
    }
    engine.state = staged.state;
    success(ticket_id.as_deref())
}
