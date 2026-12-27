//! Conditional updates from the consoles. Legacy partial POSTs keep their
//! existing semantics. Compare and merge the edited leaves under the config lock.
use super::{NexusConfig, UpdateConfigPayload};
use axum::{Json, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize)]
pub struct Edit {
    before: Value,
    after: Value,
}

type ErrorResponse = (StatusCode, Json<Value>);

fn invalid() -> ErrorResponse {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"ok":false,"error":"无效的配置修改，请刷新后重试"})),
    )
}

pub(super) fn apply_edits(
    cfg: &NexusConfig,
    edits: BTreeMap<String, Edit>,
) -> Result<UpdateConfigPayload, ErrorResponse> {
    // Only fields exposed by the existing settings form are editable here.
    // Lists are atomic. A nested edit starts with the current object, never
    // a stale object carrying unrelated credentials or model parameters.
    let current = json!({
        "bot_name":cfg.feishu.bot_name,
        "feishu_profile":cfg.feishu.profile.as_deref().unwrap_or_default(),
        "github_bot_login":cfg.github.bot_login,
        "reply_in_thread":cfg.feishu.reply_in_thread,
        "ack_reaction":cfg.feishu.ack_reaction.as_deref().unwrap_or_default(),
        "wake_keywords":cfg.feishu.wake_keywords,
        "chat_ids":cfg.feishu.chat_ids,
        "dingtalk_chat_ids":cfg.dingtalk.chat_ids,
        "dingtalk_robot_code":cfg.dingtalk.robot_code.as_deref().unwrap_or_default(),
        "github_repos":cfg.github.repos,
        "default_repo":cfg.default_repo.as_deref().unwrap_or_default(),
        "allowed_actors":cfg.allowed_actors,
        "default_target":cfg.proactive_rules.first().and_then(|r|r.default_target.as_ref()),
        "jev":cfg.jev,
        "router_llm":cfg.router_llm,
        "agent_identity":cfg.agent_identity,
    });
    // Never mix a whole object replacement and leaf edits in the same request.
    if edits.keys().any(|path| {
        path.split_once('.')
            .is_some_and(|(section, _)| edits.contains_key(section))
    }) {
        return Err(invalid());
    }
    let mut patch = json!({});
    let mut conflicts = serde_json::Map::new();
    for (field, edit) in edits {
        let (section, key) = field
            .split_once('.')
            .map_or((field.as_str(), None), |(s, k)| (s, Some(k)));
        let value = current.get(section).ok_or_else(invalid)?;
        let actual = match key {
            Some(_) if value.is_null() => &Value::Null,
            Some(key) => value.get(key).ok_or_else(invalid)?,
            None => value,
        };
        if *actual == edit.after {
            continue;
        }
        if *actual != edit.before {
            conflicts.insert(field, actual.clone());
            continue;
        }
        if let Some(key) = key {
            if !value.is_object() {
                return Err(invalid());
            }
            if patch.get(section).is_none() {
                patch[section] = value.clone();
            }
            patch[section][key] = edit.after;
        } else {
            if section == "jev" {
                patch["jev_enabled"] = json!(!edit.after.is_null());
            }
            patch[section] = edit.after;
        }
    }
    if !conflicts.is_empty() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "ok":false,"error":"其他页面已修改相同字段，请确认后再保存","conflicts":conflicts,
            })),
        ));
    }
    serde_json::from_value(patch).map_err(|_| invalid())
}
