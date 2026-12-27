//! Keep configured identifiers, workspace isolation and verified logins distinct.
use super::{SharedAppState, provision_agent_workspace_from_config};
use crate::config::NexusConfig;
use crate::infra::process::ProcessGroup;
use axum::{Json, extract::State};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

async fn output(mut command: Command) -> Option<String> {
    let mut child = ProcessGroup(
        command
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?,
    );
    let mut reader = child.0.stdout.take()?.take(256 * 1024);
    let mut text = String::new();
    let (status, _) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::try_join!(child.0.wait(), reader.read_to_string(&mut text))
    })
    .await
    .ok()?
    .ok()?;
    (status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
}

async fn read_identity(bin: &Path, args: &[&str]) -> Value {
    let mut command = Command::new(bin);
    command.args(args);
    output(command)
        .await
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

async fn integrations(cfg: &NexusConfig, bin: &Path, home: &Path) -> Value {
    let profile = present(&cfg.feishu.profile);
    let bot = present(&cfg.feishu.bot_open_id);
    let dws_profile =
        present(&cfg.agent_identity.dws_profile).or_else(|| present(&cfg.dingtalk.profile));
    let chats: Vec<_> = cfg
        .dingtalk
        .chat_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let account = present(&cfg.agent_identity.gws_account);

    let (feishu, dws, gws) = tokio::join!(
        async {
            if profile.is_none() {
                return (
                    if bot.is_none() {
                        "unconfigured"
                    } else {
                        "unprobed"
                    },
                    bot.map(str::to_owned),
                );
            }
            let info = read_identity(
                &bin.join("lark-bot"),
                &["api", "GET", "/open-apis/bot/v3/info"],
            )
            .await;
            let actual = info
                .pointer("/data/open_id")
                .or_else(|| info.pointer("/bot/open_id"))
                .and_then(Value::as_str);
            if let Some(id) = actual.filter(|id| !id.trim().is_empty())
                && info.get("code").is_none_or(|code| code == 0)
                && bot.is_none_or(|expected| expected == id)
            {
                ("verified", Some(id.to_owned()))
            } else {
                ("failed", bot.map(str::to_owned))
            }
        },
        async {
            if dws_profile.is_none()
                && chats.is_empty()
                && present(&cfg.dingtalk.robot_code).is_none()
                && present(&cfg.dingtalk.bot_open_id).is_none()
            {
                return "unconfigured";
            }
            if dws_profile.is_none() || chats.is_empty() {
                return "unprobed";
            }
            let result = read_identity(
                &bin.join("dws-agent"),
                &["chat", "+my-groups", "--format", "json"],
            )
            .await;
            if let Some(groups) = result["groups"].as_array()
                && chats
                    .iter()
                    .all(|id| groups.iter().any(|group| group["conversationId"] == *id))
            {
                "verified"
            } else {
                "failed"
            }
        },
        async {
            let Some(account) = account else {
                return "unconfigured";
            };
            let result = read_identity(&bin.join("gws-agent"), &["auth", "status"]).await;
            if result["token_valid"] == true
                && result["user"]
                    .as_str()
                    .is_some_and(|login| login.eq_ignore_ascii_case(account))
            {
                "verified"
            } else {
                "failed"
            }
        }
    );
    json!({
        "feishu":{"bot_name":cfg.feishu.bot_name,"bot_open_id":feishu.1,"profile":profile,
            "isolated":profile.is_some(),"verification":feishu.0},
        "dws":{"profile":dws_profile,"chat_ids":chats,"robot_code":present(&cfg.dingtalk.robot_code),
            "bot_open_id":present(&cfg.dingtalk.bot_open_id),"config_dir":home.join("dws"),
            "isolated":home.join("dws/profiles.json").is_file(),"verification":dws},
        "gws":{"account":account,"config_dir":home.join("gws"),
            "isolated":home.join("gws").is_dir(),"verification":gws}
    })
}

pub(super) async fn status(State(app): State<SharedAppState>) -> Json<Value> {
    let cfg = {
        let guard = app.config.lock().unwrap();
        if provision_agent_workspace_from_config(&guard).is_err() {
            return Json(json!({"ok":false,"error":"无法初始化身份工作空间"}));
        }
        guard.clone()
    };
    let abs_state_dir =
        std::fs::canonicalize(&cfg.state_dir).unwrap_or_else(|_| cfg.state_dir.clone());
    let worker_bin = abs_state_dir.join("worker-bin");
    let gitconfig_path = abs_state_dir.join("worker-gitconfig");
    let agent_home = abs_state_dir.join("agent-home");
    let gh_home = agent_home.join("gh");
    let gws_home = agent_home.join("gws");
    let dws_home = agent_home.join("dws");
    let home = std::env::var("HOME").unwrap_or_default();
    let clean_path = format!(
        "{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
    );
    let git = |field: &str, isolated: bool| {
        let mut command = Command::new("git");
        command
            .env("PATH", &clean_path)
            .args(["config", "--global", field]);
        if isolated {
            command.env("GIT_CONFIG_GLOBAL", &gitconfig_path);
        }
        output(command)
    };
    let mut host = Command::new("gh");
    host.env("PATH", &clean_path)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_CONFIG_DIR")
        .args(["api", "user", "--jq", ".login"]);
    let mut agent = Command::new(worker_bin.join("gh-agent"));
    agent.args(["api", "user", "--jq", ".login"]);
    let (
        host_git_name,
        host_git_email,
        agent_git_name,
        agent_git_email,
        host_gh_login,
        agent_gh_login,
        services,
    ) = tokio::join!(
        git("user.name", false),
        git("user.email", false),
        git("user.name", true),
        git("user.email", true),
        output(host),
        output(agent),
        integrations(&cfg, &worker_bin, &agent_home)
    );
    let agent_gh_ok = agent_gh_login.is_some();
    let agent_gh_note = if agent_gh_ok {
        "已认证"
    } else {
        "待登录或探测失败"
    };
    let has_dedicated_gh_token = cfg
        .agent_identity
        .github_agent_token
        .as_ref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_isolated_gh_hosts = gh_home.join("hosts.yml").exists();
    let gh_is_isolated = !cfg.agent_identity.use_host_gh
        && (cfg.agent_identity.isolate_gh_config
            || has_dedicated_gh_token
            || has_isolated_gh_hosts);

    Json(serde_json::json!({
        "ok": true,
        "workspace": {
            "state_dir": abs_state_dir,
            "agent_home": agent_home,
            "worker_bin": worker_bin,
            "gitconfig_path": gitconfig_path,
            "gh_config_dir": gh_home,
            "gws_config_dir": gws_home,
            "dws_config_dir": dws_home,
        },
        "git": {
            "host_name": host_git_name.as_deref().unwrap_or_default(),
            "host_email": host_git_email.as_deref().unwrap_or_default(),
            "agent_name": agent_git_name.as_deref().unwrap_or_default(),
            "agent_email": agent_git_email.as_deref().unwrap_or_default(),
            "isolated": agent_git_name.is_some() && agent_git_email.is_some(),
        },
        "github": {
            "host_login": host_gh_login.as_deref().unwrap_or_default(),
            "agent_login": agent_gh_login.as_deref().unwrap_or_default(),
            "configured_bot_login": cfg.github.bot_login,
            "agent_authenticated": agent_gh_ok,
            "agent_note": agent_gh_note,
            "isolated": gh_is_isolated,
            "has_dedicated_token": has_dedicated_gh_token,
            "has_isolated_hosts_yml": has_isolated_gh_hosts,
            "login_cmd": format!("GH_CONFIG_DIR='{}' gh auth login", gh_home.display()),
        },
        "feishu":services["feishu"],
        "dws":services["dws"],
        "gws":services["gws"]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    async fn services_require_independent_matching_probe_evidence() {
        let root = std::env::temp_dir().join(format!("nexus-id-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut cfg = NexusConfig::default_with_state_dir(root.clone());
        let empty = integrations(&cfg, &root, &root).await;
        for service in ["feishu", "gws", "dws"] {
            assert_eq!(empty[service]["verification"], "unconfigured");
        }
        assert!(empty["dws"]["robot_code"].is_null());
        assert!(empty["dws"]["bot_open_id"].is_null());
        cfg.dingtalk.profile = Some("demo".into());
        cfg.agent_identity.gws_account = Some("test@example.org".into());
        cfg.feishu.profile = Some("demo".into());
        let partial = integrations(&cfg, &root, &root).await;
        assert_eq!(partial["dws"]["verification"], "unprobed");
        assert_eq!(partial["gws"]["verification"], "failed");
        assert_eq!(partial["feishu"]["verification"], "failed");

        for (name, response) in [
            ("lark-bot", json!({"data":{"open_id":"current"}})),
            ("dws-agent", json!({"groups":[{"conversationId":"chat"}]})),
            (
                "gws-agent",
                json!({"token_valid":true,"user":"test@example.org","other":"SECRET"}),
            ),
        ] {
            let bin = root.join(name);
            fs::write(&bin, format!("#!/bin/sh\necho '{response}'\n")).unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        cfg.dingtalk.chat_ids = vec!["chat".into()];
        let verified = integrations(&cfg, &root, &root).await;
        for service in ["feishu", "gws", "dws"] {
            assert_eq!(verified[service]["verification"], "verified");
        }
        assert_eq!(verified["feishu"]["bot_open_id"], "current");
        assert!(!verified.to_string().contains("SECRET"));

        cfg.agent_identity.gws_account = Some("other@example.org".into());
        cfg.feishu.bot_open_id = Some("other".into());
        let changed = integrations(&cfg, &root, &root).await;
        assert_eq!(changed["gws"]["verification"], "failed");
        assert_eq!(changed["feishu"]["verification"], "failed");
        assert_eq!(changed["dws"]["verification"], "verified");
        fs::remove_dir_all(root).unwrap();
    }
}
