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

fn field_error(field: &str, message: &str) -> ErrorResponse {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"ok":false,"field":field,"error":message})),
    )
}

// Keep names and browser URL handling in sync with web/src/api/settings.ts.
// Do not let a URL parser silently collapse ".." or decode separators.
fn repository(input: &str) -> Option<String> {
    let raw = input.trim();
    let name = if let Some((scheme, rest)) = raw.split_once("://") {
        let (host, path) = rest.split_once('/')?;
        if !["http", "https"]
            .iter()
            .any(|s| scheme.eq_ignore_ascii_case(s))
            || !["github.com", "www.github.com"]
                .iter()
                .any(|s| host.eq_ignore_ascii_case(s))
        {
            return None;
        }
        let path = path.split(['?', '#']).next()?;
        let path = path.strip_suffix('/').unwrap_or(path);
        if !path.contains('/') {
            return None;
        }
        path.strip_suffix(".git").unwrap_or(path)
    } else {
        raw
    };
    if name.contains('/') {
        crate::sop::Github::new("gh".into(), name.to_owned()).ok()?;
    } else if name.is_empty()
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(name.to_owned())
}

fn commit_email(input: &str) -> bool {
    let Some((local, host)) = input.split_once('@') else {
        return false;
    };
    input.len() <= 254
        && (1..=64).contains(&local.len())
        && local.split('.').all(|part| !part.is_empty())
        && local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c))
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

pub(super) fn validate(
    cfg: &NexusConfig,
    payload: &mut UpdateConfigPayload,
) -> Result<(), ErrorResponse> {
    let hint = "请输入 owner/repo、GitHub 仓库网址或本地仓库别名";
    if let Some(repo) = &mut payload.default_repo
        && !repo.trim().is_empty()
    {
        *repo = repository(repo)
            .filter(|name| name.contains('/') || cfg.repositories.contains_key(name))
            .ok_or_else(|| {
                field_error(
                    "default_repo",
                    "请输入 owner/repo、GitHub 仓库网址或已配置的本地仓库别名",
                )
            })?;
    }
    if let Some(repos) = &mut payload.github_repos {
        for (i, repo) in repos.iter_mut().enumerate() {
            *repo = repository(repo).ok_or_else(|| {
                field_error("github_repos", &format!("第 {} 项格式无效。{hint}", i + 1))
            })?;
        }
        let mut seen = std::collections::HashSet::new();
        repos.retain(|repo| seen.insert(repo.clone()));
    }
    if let Some(identity) = &mut payload.agent_identity {
        let email = identity.git_user_email.trim();
        if !commit_email(email) {
            return Err(field_error(
                "agent_identity.git_user_email",
                "请输入有效的 Git 提交邮箱，例如 name@example.com",
            ));
        }
        identity.git_user_email = email.to_owned();
    }
    Ok(())
}
