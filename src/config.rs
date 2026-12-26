//! Configuration schema (`NexusConfig`) and host CLI toolchain probing (`probe_environment`).

use crate::adapters::feishu::FeishuAdapterConfig;
use crate::adapters::github::GithubAdapterConfig;
use crate::adapters::im_channels::DingtalkAdapterConfig;
use crate::core::gate::SourceAdmissionPolicy;
use crate::core::model::{
    AcceptMode, AdmissionStrength, ExecutionTarget, ProactiveRule, ThinkEffort,
};
use crate::router::jev_http::HttpJevConfig;
use crate::router::orchestrator::RouterLlmConfig;
pub use crate::sop::approval::ReleaseRiskPolicy;
use crate::workers::preflight::WorkspaceProfile;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Isolated Agent identity and CLI workspace configuration (`<state_dir>/agent-home/`).
/// Ensures Nexus (and all its Workers) operate under their own dedicated Git, GitHub (`gh`),
/// Feishu (`lark-cli`), Google Workspace (`gws`), and DingTalk (`dws`) accounts without
/// polluting or sharing the user's personal host CLI sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentIdentityConfig {
    /// Dedicated Git commit author/committer name for Nexus Workers.
    pub git_user_name: String,
    /// Dedicated Git commit author/committer email for Nexus Workers.
    pub git_user_email: String,
    /// Optional dedicated GitHub Personal Access Token (`GH_TOKEN`) for Nexus's own GitHub account.
    #[serde(default)]
    pub github_agent_token: Option<String>,
    /// When `true` (or when `github_agent_token` is set), isolates `GH_CONFIG_DIR` to `<state_dir>/agent-home/gh`
    /// so Nexus never touches the host user's `~/.config/gh`.
    #[serde(default)]
    pub isolate_gh_config: bool,
    /// When `true`, Workers deliberately reuse the **host user's** `gh` login
    /// (`~/.config/gh`) instead of the isolated Agent account. Takes precedence
    /// over `isolate_gh_config` / `github_agent_token`. Useful when the Agent
    /// account has only read access to the target repositories.
    #[serde(default)]
    pub use_host_gh: bool,
    /// Optional dedicated Google Workspace (`gws`) account email/profile for `gws-agent`.
    #[serde(default)]
    pub gws_account: Option<String>,
    /// Optional dedicated DingTalk (`dws`) profile for `dws-agent`.
    #[serde(default)]
    pub dws_profile: Option<String>,
}

impl Default for AgentIdentityConfig {
    fn default() -> Self {
        Self {
            git_user_name: "Nexus Agent (奈克斯)".to_owned(),
            git_user_email: "nexus-agent@users.noreply.github.com".to_owned(),
            github_agent_token: None,
            isolate_gh_config: false,
            use_host_gh: false,
            gws_account: None,
            dws_profile: None,
        }
    }
}

/// A separate, tool-free completion before a GitHub issue PR is handed off.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerConfig {
    pub provider: String,
    pub model: String,
    pub think_effort: ThinkEffort,
    pub timeout_seconds: u64,
}

/// Top-level configuration for a Nexus daemon instance (`<state_dir>/config.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NexusConfig {
    pub state_dir: PathBuf,
    pub worktree_root: PathBuf,
    pub http_addr: String,
    pub accept_mode: AcceptMode,
    pub max_concurrent_workers: usize,
    pub feishu: FeishuAdapterConfig,
    #[serde(default)]
    pub dingtalk: DingtalkAdapterConfig,
    pub github: GithubAdapterConfig,
    #[serde(default)]
    pub agent_identity: AgentIdentityConfig,
    #[serde(default)]
    pub default_repo: Option<String>,
    pub repositories: BTreeMap<String, PathBuf>,
    /// Full owner/name keys only. Unconfigured repositories skip launch checks.
    #[serde(default)]
    pub workspace_profiles: BTreeMap<String, WorkspaceProfile>,
    /// File-only rules for Nexus-managed release writes, keyed by GitHub owner/name.
    #[serde(default)]
    pub release_risk_policies: BTreeMap<String, ReleaseRiskPolicy>,
    pub allowed_actors: HashSet<String>,
    pub allowed_bots: HashSet<String>,
    pub proactive_rules: Vec<ProactiveRule>,
    pub router_llm: RouterLlmConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<ReviewerConfig>,
    pub jev: Option<HttpJevConfig>,
}

impl NexusConfig {
    pub fn github_issue_worker(&self) -> Option<&ExecutionTarget> {
        self.proactive_rules.iter()
            .find(|rule| rule.enabled && rule.id == "bug_repro_fix")
            .and_then(|rule| rule.default_target.as_ref())
    }

    pub fn default_with_state_dir(state_dir: PathBuf) -> Self {
        let worktree_root = state_dir.join("worktrees");
        Self {
            state_dir,
            worktree_root,
            http_addr: "127.0.0.1:3082".to_owned(),
            accept_mode: AcceptMode::Auto,
            max_concurrent_workers: 4,
            feishu: FeishuAdapterConfig::default(),
            dingtalk: DingtalkAdapterConfig::default(),
            github: GithubAdapterConfig::default(),
            agent_identity: AgentIdentityConfig::default(),
            default_repo: Some("xdlkc/nexus".to_owned()),
            repositories: BTreeMap::new(),
            workspace_profiles: BTreeMap::new(),
            release_risk_policies: BTreeMap::new(),
            allowed_actors: HashSet::new(),
            allowed_bots: HashSet::from(["ci-bot".to_owned(), "github-actions[bot]".to_owned()]),
            proactive_rules: vec![ProactiveRule {
                id: "bug_repro_fix".to_owned(),
                name: "Proactive Bug Reproduction & Fix".to_owned(),
                description: "Reproduce reported bugs or panics and open a fix PR".to_owned(),
                match_criteria: "Message reports a concrete bug, stack trace, or failing test"
                    .to_owned(),
                enabled: true,
                default_target: None,
            }],
            router_llm: RouterLlmConfig::default(),
            reviewer: None,
            jev: None,
        }
    }

    pub fn config_file_path(state_dir: &Path) -> PathBuf {
        state_dir.join("config.json")
    }

    pub(crate) fn validate_workspace_profiles(&self) -> anyhow::Result<()> {
        for repo in self.workspace_profiles.keys() {
            crate::sop::Github::new("gh".into(), repo.clone())?;
        }
        Ok(())
    }

    pub fn release_risk_policy(&self, repo: &str) -> Option<&ReleaseRiskPolicy> {
        self.release_risk_policies
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(repo))
            .map(|(_, policy)| policy)
    }

    fn validate_release_policies(&self) -> anyhow::Result<()> {
        let mut seen = HashSet::new();
        for (repo, policy) in &self.release_risk_policies {
            crate::sop::Github::new("gh".into(), repo.clone())?;
            anyhow::ensure!(
                seen.insert(repo.to_ascii_lowercase()),
                "duplicate release policy for {repo}"
            );
            policy.validate()?;
        }
        Ok(())
    }

    pub fn workspace_profile(&self, repo: &str) -> WorkspaceProfile {
        // A local short alias may refer to different owners. Resolve it only
        // against the actual configured checkout, never by basename alone.
        let canonical = if repo.contains('/') {
            Some(repo)
        } else {
            self.repositories.get(repo).and_then(|checkout| {
                let mut matches = self.repositories.iter().filter(|(name, path)| {
                    *path == checkout
                        && name.split_once('/').is_some_and(|(_, short)| short == repo)
                });
                let (name, _) = matches.next()?;
                matches.next().is_none().then_some(name.as_str())
            })
        };
        canonical
            .and_then(|name| self.workspace_profiles.get(name))
            .copied()
            .unwrap_or_default()
    }

    pub fn load_or_default(state_dir: &Path) -> anyhow::Result<Self> {
        let path = Self::config_file_path(state_dir);
        if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            let cfg: Self = serde_json::from_str(&raw)?;
            cfg.validate_workspace_profiles()?;
            cfg.validate_release_policies()?;
            Ok(cfg)
        } else {
            Ok(Self::default_with_state_dir(state_dir.to_path_buf()))
        }
    }

    pub fn save(&self) -> anyhow::Result<PathBuf> {
        std::fs::create_dir_all(&self.state_dir)?;
        let path = Self::config_file_path(&self.state_dir);
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(&path, json)?;
        Ok(path)
    }

    /// Synchronizes `self.repositories` local checkout paths from `self.github.repos`.
    pub fn sync_local_repositories(&mut self) {
        let cwd = std::env::current_dir().ok();
        let parent_dir = cwd.as_ref().and_then(|d| d.parent().map(|p| p.to_path_buf()));
        for r in &self.github.repos {
            let short = r.rsplit('/').next().unwrap_or(r);
            if let Some(base) = &parent_dir {
                let candidate = base.join(short);
                if candidate.exists() {
                    self.repositories.insert(r.clone(), candidate.clone());
                    self.repositories.insert(short.to_owned(), candidate);
                    continue;
                }
            }
            if let Some(cur) = &cwd
                && cur.file_name().and_then(|n| n.to_str()) == Some(short)
            {
                self.repositories.insert(r.clone(), cur.clone());
                self.repositories.insert(short.to_owned(), cur.clone());
            }
        }
    }

    /// Builds the Tier-0 `SourceAdmissionPolicy` from configured allowlists.
    /// If `allowed_actors` is empty, defaults to allowing addressed and inferred messages during onboarding.
    pub fn admission_policy(&self) -> SourceAdmissionPolicy {
        if self.allowed_actors.is_empty() {
            SourceAdmissionPolicy {
                allowed_actors: HashSet::new(),
                allowed_bots: self.allowed_bots.clone(),
                unlisted_addressed: AdmissionStrength::Explicit,
                listed_unaddressed: AdmissionStrength::Inferred,
                unlisted_unaddressed: AdmissionStrength::Inferred,
            }
        } else {
            SourceAdmissionPolicy {
                allowed_actors: self.allowed_actors.clone(),
                allowed_bots: self.allowed_bots.clone(),
                unlisted_addressed: AdmissionStrength::Explicit,
                listed_unaddressed: AdmissionStrength::Inferred,
                unlisted_unaddressed: AdmissionStrength::NotAdmitted,
            }
        }
    }
}

/// Probe result for a single external CLI tool (`lark-cli`, `gh`, `claude`, `codex`, `pi`, `opencode`, `agy`, `gws`, `dws`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolProbe {
    pub binary: String,
    pub installed: bool,
    pub version_or_note: String,
}

/// Probes the host environment for peripheral and worker harness CLIs (`nexus setup`).
pub fn probe_environment() -> Vec<ToolProbe> {
    let home = std::env::var("HOME").unwrap_or_default();
    let current_path = std::env::var("PATH").unwrap_or_default();
    let augmented_path = format!(
        "{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:{current_path}"
    );

    let tools = [
        ("lark-cli", &["--version"][..]),
        ("gh", &["--version"][..]),
        ("git", &["--version"][..]),
        ("pi", &["--version"][..]),
        ("claude", &["--version"][..]),
        ("codex", &["--version"][..]),
        ("opencode", &["--version"][..]),
        ("agy", &["--version"][..]),
        ("gws", &["--version"][..]),
        ("dws", &["--version"][..]),
    ];

    tools
        .into_iter()
        .map(|(bin, args)| {
            match Command::new(bin)
                .env("PATH", &augmented_path)
                .args(args)
                .output()
            {
                Ok(out) => {
                    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    let first_line = text
                        .lines()
                        .next()
                        .unwrap_or("installed")
                        .chars()
                        .take(80)
                        .collect();
                    ToolProbe {
                        binary: bin.to_owned(),
                        installed: true,
                        version_or_note: first_line,
                    }
                }
                Err(_) => ToolProbe {
                    binary: bin.to_owned(),
                    installed: false,
                    version_or_note: "not found in PATH".to_owned(),
                },
            }
        })
        .collect()
}
