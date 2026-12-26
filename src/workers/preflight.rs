//! Repository-specific launch checks. Configuration selects a fixed template;
//! executable names, arguments, working directories and deadlines stay here.

use super::driver::append_worker_trace_step;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "profile", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WorkspaceProfile {
    // Struct variants make serde reject extra fields even on parameterless profiles.
    Disabled {},
    RustLocked {},
    RustWeb {
        #[serde(default)]
        bootstrap: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightCheck {
    Manifest(&'static str),
    Probe(&'static str),
    CargoMetadata,
    BootstrapWeb,
}

/// Only server-authored diagnostics go into the report and JSONL trace.
/// Even version probes can print arbitrary data or local credentials.
#[derive(Debug, Serialize)]
pub struct PreflightResult {
    pub profile: &'static str,
    pub check: String,
    pub passed: bool,
    pub message: String,
}

impl Default for WorkspaceProfile {
    fn default() -> Self {
        Self::Disabled {}
    }
}

impl WorkspaceProfile {
    pub fn enabled(self) -> bool {
        !matches!(self, Self::Disabled {})
    }

    fn name(self) -> &'static str {
        match self {
            Self::Disabled {} => "disabled",
            Self::RustLocked {} => "rust-locked",
            Self::RustWeb { .. } => "rust-web",
        }
    }

    fn checks(self) -> Vec<PreflightCheck> {
        use PreflightCheck::*;
        if !self.enabled() {
            return vec![];
        }
        let mut checks = vec![Manifest("Cargo.toml"), Manifest("Cargo.lock")];
        if matches!(self, Self::RustWeb { .. }) {
            checks.extend([
                Manifest("web/package.json"),
                Manifest("web/package-lock.json"),
            ]);
        }
        checks.extend([Probe("cargo"), CargoMetadata]);
        if let Self::RustWeb { bootstrap } = self {
            checks.extend([Probe("node"), Probe("npm")]);
            if bootstrap {
                checks.push(BootstrapWeb);
            }
        }
        checks
    }

    pub fn verification_commands(self) -> &'static [&'static str] {
        match self {
            Self::Disabled {} => &[],
            Self::RustLocked {} => &["cargo test --locked"],
            Self::RustWeb { .. } => &["cargo test --locked", "cd web && npm run build"],
        }
    }

    pub(crate) fn append_verification(self, prompt: &mut String) {
        if self.enabled() {
            prompt.push_str(&format!(
                "\n\n## Workspace verification ({})\nBefore reporting code changes, run these checks from the repository root and report the results.",
                self.name()
            ));
            for command in self.verification_commands() {
                prompt.push_str(&format!("\n- `{command}`"));
            }
        }
    }

    pub(crate) async fn run(
        self,
        worktree: &Path,
        state_dir: &Path,
        ticket_id: &str,
        assignment_id: &str,
        still_current: impl Fn() -> bool,
    ) -> Result<(), String> {
        let mut seq = 0;
        for check in self.checks() {
            // A stop or target switch also cancels a long install. The runtime
            // checks ownership once more before publishing a report or launching.
            let outcome = tokio::select! {
                biased;
                _ = async {
                    while still_current() {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                } => break,
                outcome = check.execute(worktree, state_dir, ticket_id) => outcome,
            };
            let result = PreflightResult {
                profile: self.name(),
                check: check.label(),
                passed: outcome.is_ok(),
                message: outcome.unwrap_or_else(|error| error),
            };
            append_worker_trace_step(
                state_dir,
                &mut seq,
                assignment_id,
                ticket_id,
                "preflight",
                format!("{} · {}", result.profile, result.check),
                serde_json::json!(result).to_string(),
            );
            if !result.passed {
                return Err(format!(
                    "Workspace preflight failed ({}) at `{}`. {}",
                    result.profile, result.check, result.message
                ));
            }
        }
        Ok(())
    }
}

const METADATA_ARGS: &[&str] = &["metadata", "--locked", "--format-version", "1"];
const NPM_CI_ARGS: &[&str] = &["ci", "--ignore-scripts", "--no-audit", "--no-fund"];

impl PreflightCheck {
    /// Resolve the fixed check from a recorded result. Discard the diagnostic
    /// and never treat the recorded label itself as a command or path.
    pub(super) fn observed(detail: &str) -> Option<(Self, bool)> {
        #[derive(Deserialize)]
        struct Outcome<'a> {
            check: &'a str,
            passed: bool,
        }
        let outcome: Outcome = serde_json::from_str(detail).ok()?;
        let all = WorkspaceProfile::RustWeb { bootstrap: true };
        let check = all
            .checks()
            .into_iter()
            .find(|c| c.label() == outcome.check)?;
        Some((check, outcome.passed))
    }

    fn label(self) -> String {
        match self {
            Self::Manifest(path) => path.into(),
            Self::Probe(tool) => format!("{tool} --version"),
            Self::CargoMetadata => format!("cargo {}", METADATA_ARGS.join(" ")),
            Self::BootstrapWeb => format!("cd web && npm {}", NPM_CI_ARGS.join(" ")),
        }
    }

    async fn execute(
        self,
        root: &Path,
        state_dir: &Path,
        ticket_id: &str,
    ) -> Result<String, String> {
        match self {
            Self::Manifest(path) => validate_manifest(root, path).await,
            Self::Probe(tool) => {
                run_command(
                    root,
                    state_dir,
                    tool,
                    &["--version"],
                    5,
                    &format!("Install {tool} and check the daemon's PATH."),
                )
                .await
            }
            Self::CargoMetadata => {
                run_command(
                    root,
                    state_dir,
                    "cargo",
                    METADATA_ARGS,
                    30,
                    "Check the Rust toolchain, dependency access and Cargo.lock consistency.",
                )
                .await
            }
            Self::BootstrapWeb => bootstrap_web(root, state_dir, ticket_id).await,
        }
    }
}

async fn bootstrap_web(root: &Path, state_dir: &Path, ticket_id: &str) -> Result<String, String> {
    let web = root.join("web");
    // npm may create node_modules before it fails. Keep a per-ticket marker
    // outside the checkout across stops, timeouts and assignment changes.
    let pending = state_dir.join(format!("{ticket_id}.npm-ci.pending"));
    match web.join("node_modules").symlink_metadata() {
        Ok(meta) if meta.is_dir() => {
            if pending
                .try_exists()
                .map_err(|_| "Cannot check the previous npm install.")?
            {
                return Err("Previous npm ci did not finish. Move incomplete web/node_modules aside and retry.".into());
            }
            return Ok("Reusing existing web/node_modules.".into());
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err("Check that web/node_modules is a local directory.".into()),
    }
    if let Err(err) = std::fs::File::create_new(&pending)
        && err.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err("Cannot record npm setup in the state directory.".into());
    }
    run_command(
        &web,
        state_dir,
        "npm",
        NPM_CI_ARGS,
        120,
        "Check the web lockfile and registry access. Move any partial web/node_modules aside before retrying.",
    )
    .await?;
    std::fs::remove_file(pending)
        .map_err(|_| "Cannot clear npm setup state. Check state directory permissions.")?;
    Ok("Installed web dependencies with lifecycle scripts disabled.".into())
}

async fn run_command(
    cwd: &Path,
    state_dir: &Path,
    program: &str,
    args: &[&str],
    seconds: u64,
    remedy: &str,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .current_dir(cwd)
        .args(args)
        .process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // Use the worker shim path. Unlike harnesses, preflight needs no
    // provider or NEXUS_* keys either, so only inherit toolchain settings.
    let state_dir = state_dir
        .canonicalize()
        .map_err(|_| "Check the worker state directory.")?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(state_dir.join("worker-bin"))
        .chain(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    command
        .env_clear()
        .env("GIT_CONFIG_GLOBAL", state_dir.join("worker-gitconfig"))
        .env(
            "PATH",
            std::env::join_paths(paths).map_err(|_| "Check the daemon's PATH.")?,
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NPM_CONFIG_USERCONFIG", "/dev/null");
    for key in [
        "HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "TMPDIR",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }

    let mut group = ProcessGroup(
        command
            .spawn()
            .map_err(|err| format!("Could not start {program} ({}). {remedy}", err.kind()))?,
    );
    match tokio::time::timeout(Duration::from_secs(seconds), group.0.wait()).await {
        Err(_) => Err(format!("Command timed out after {seconds}s. {remedy}")),
        Ok(Err(err)) => Err(format!(
            "Could not run {program} ({}). {remedy}",
            err.kind()
        )),
        Ok(Ok(status)) if !status.success() => Err(format!("Command failed ({status}). {remedy}")),
        Ok(Ok(_)) => Ok("Command succeeded.".into()),
    }
}

/// Cargo and npm can spawn helpers which would otherwise outlive the slot on
/// timeout or cancellation. Tokio kills and reaps the direct child on drop.
struct ProcessGroup(Child);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.id() {
            // SAFETY: process_group(0) creates a private group led by this child.
            // Its positive PID cannot be reused while the child is unreaped.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

async fn validate_manifest(root: &Path, relative: &str) -> Result<String, String> {
    let path = root.join(relative);
    let web = relative.starts_with("web/");
    if web
        && !root
            .join("web")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
    {
        return Err("Restore the web/ directory inside this worktree.".into());
    }
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        return Err(format!(
            "Restore a non-empty regular file at {relative} in the worktree."
        ));
    }
    if web {
        // Bound parsing even if the file grows after the metadata check.
        const LIMIT: u64 = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| "Check file permissions.")?;
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| "Check file permissions.")?;
        if bytes.len() as u64 > LIMIT {
            return Err("The web manifest exceeds the 16 MiB limit.".into());
        }
        let json: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("Fix the invalid JSON in {relative}."))?;
        if !json.is_object()
            || (relative == "web/package-lock.json"
                && json["lockfileVersion"].as_u64().unwrap_or(0) == 0)
        {
            return Err(format!("Restore a valid npm manifest at {relative}."));
        }
    }
    Ok(format!("Found {relative}."))
}
