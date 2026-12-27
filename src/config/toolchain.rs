//! Bounded CLI diagnostics shared by setup and both consoles.
use crate::infra::process::ProcessGroup;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::{io::AsyncReadExt, process::Command, sync::Mutex, time::timeout};

const TOOLS: [&str; 10] = [
    "lark-cli", "gh", "git", "pi", "claude", "codex", "opencode", "agy", "gws", "dws",
];
const DEADLINE: Duration = Duration::from_secs(2);
const CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ready,
    Missing,
    Failed,
    Timeout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolProbe {
    pub binary: String,
    // Existing clients use this as a readiness flag.
    pub installed: bool,
    pub version_or_note: String,
    pub status: ToolStatus,
}

fn search_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = std::env::var("PATH").unwrap_or_default();
    format!("{home}/.local/bin:{home}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:{path}")
}

async fn probe(binary: &str, path: &str, deadline: Duration) -> ToolProbe {
    use ToolStatus::*;
    let result = |status, note: String| ToolProbe {
        binary: binary.into(),
        installed: status == Ready,
        version_or_note: note,
        status,
    };
    let mut child = match Command::new(binary)
        .env("PATH", path)
        .arg("--version")
        .process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => ProcessGroup(child),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return result(Missing, "not found in PATH".into());
        }
        Err(e) => return result(Failed, format!("无法启动 ({})", e.kind())),
    };
    // Discard stderr and all failed output. Only show one bounded version line.
    let mut stdout = child.0.stdout.take().unwrap().take(4096);
    let mut bytes = Vec::new();
    let output = timeout(deadline, async {
        tokio::try_join!(child.0.wait(), stdout.read_to_end(&mut bytes))
    })
    .await;
    match output {
        Err(_) => result(Timeout, format!("探测超时 ({} ms)", deadline.as_millis())),
        Ok(Err(e)) => result(Failed, format!("无法读取版本 ({})", e.kind())),
        Ok(Ok((status, _))) if !status.success() => result(
            Failed,
            status
                .code()
                .map_or_else(|| "进程异常终止".into(), |code| format!("退出码 {code}")),
        ),
        Ok(Ok(_)) => {
            let text = String::from_utf8_lossy(&bytes);
            let line: String = text
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            if line.is_empty() {
                result(Failed, "未返回版本信息".into())
            } else {
                result(Ready, line)
            }
        }
    }
}

async fn probe_all(path: &str, deadline: Duration) -> Vec<ToolProbe> {
    join_all(TOOLS.iter().map(|bin| probe(bin, path, deadline))).await
}

/// Retain the synchronous setup API, including for callers already inside Tokio.
pub fn probe_environment() -> Vec<ToolProbe> {
    std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tool probe runtime")
            .block_on(probe_all(&search_path(), DEADLINE))
    })
    .join()
    .expect("tool probe thread")
}

/// Shared by all requests on one daemon. Only tool readers wait on this lock.
#[derive(Clone)]
pub(crate) struct ProbeCache {
    path: String,
    deadline: Duration,
    latest: Arc<Mutex<Option<(Instant, Vec<ToolProbe>)>>>,
}

impl Default for ProbeCache {
    fn default() -> Self {
        Self {
            path: search_path(),
            deadline: DEADLINE,
            latest: Default::default(),
        }
    }
}

impl ProbeCache {
    pub(crate) async fn get(&self, refresh: bool) -> Vec<ToolProbe> {
        let requested = Instant::now();
        let mut cache = self.latest.lock().await;
        if let Some((at, results)) = cache.as_ref()
            && (*at >= requested || (!refresh && at.elapsed() < CACHE_TTL))
        {
            return results.clone();
        }
        let results = probe_all(&self.path, self.deadline).await;
        *cache = Some((Instant::now(), results.clone()));
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    fn script(dir: &Path, bin: &str, body: &str) {
        let path = dir.join(bin);
        fs::write(
            &path,
            format!("#!/bin/sh\necho called >> \"$0.log\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn failed_version_never_reports_ready_or_exposes_stderr() {
        let dir = std::env::temp_dir().join(format!("nexus-versions-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.to_str().unwrap();
        let absent = probe("dws", path, DEADLINE).await;
        assert_eq!(absent.status, ToolStatus::Missing);
        script(
            &dir,
            "dws",
            "echo 'fixture: cannot load package SECRET' >&2; exit 1",
        );
        let broken = probe("dws", path, DEADLINE).await;
        assert_eq!(broken.status, ToolStatus::Failed);
        assert!(!broken.installed);
        assert_eq!(broken.version_or_note, "退出码 1");
        script(&dir, "dws", "echo 'SECRET'; exit 2");
        let broken = probe("dws", path, DEADLINE).await;
        assert_eq!(broken.status, ToolStatus::Failed);
        assert!(!broken.installed);
        assert_eq!(broken.version_or_note, "退出码 2");
        script(&dir, "dws", "exit 0");
        assert_eq!(
            probe("dws", path, DEADLINE).await.status,
            ToolStatus::Failed
        );
        script(&dir, "dws", "echo 'dws 1.0'");
        let ready = probe("dws", path, DEADLINE).await;
        assert!(ready.installed);
        assert_eq!(ready.status, ToolStatus::Ready);
        assert_eq!(ready.version_or_note, "dws 1.0");
        fs::remove_dir_all(dir).unwrap();
    }

    fn assert_batch(results: &[ToolProbe], slow: bool, version: &str) {
        assert_eq!(results.len(), TOOLS.len());
        for (probe, bin) in results.iter().zip(TOOLS) {
            assert_eq!(probe.binary, bin);
            if slow && bin == "lark-cli" {
                assert_eq!(probe.status, ToolStatus::Timeout, "{probe:?}");
                assert!(!probe.installed);
            } else {
                assert_eq!(probe.status, ToolStatus::Ready, "{probe:?}");
                assert!(probe.installed);
                assert_eq!(probe.version_or_note, version, "{bin}");
            }
        }
    }

    // Keep the I/O driver running during synchronous process launches, as in
    // the daemon. Use its real per-tool deadline even under parallel test load.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slow_tool_times_out_independently_and_refreshes_share_one_probe() {
        let dir = std::env::temp_dir().join(format!("nexus-probes-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for bin in TOOLS {
            script(&dir, bin, "echo 'v1'");
        }
        let cache = ProbeCache {
            path: dir.to_string_lossy().into_owned(),
            ..ProbeCache::default()
        };
        let assert_calls = |count| {
            for bin in TOOLS {
                let log = fs::read_to_string(dir.join(format!("{bin}.log"))).unwrap();
                assert_eq!(log.lines().count(), count, "{bin}");
            }
        };
        let (a, b) = tokio::join!(cache.get(false), cache.get(false));
        assert_batch(&a, false, "v1");
        assert_batch(&b, false, "v1");
        assert_calls(1);

        // Close stdout before sleeping. A version line and EOF alone cannot
        // establish success. exec leaves just one process to time out and reap.
        script(&dir, "lark-cli", "echo 'v1'; exec /bin/sleep 10 >&-");
        let (a, b) = tokio::join!(cache.get(true), cache.get(true));
        assert_batch(&a, true, "v1");
        assert_batch(&b, true, "v1");
        assert_calls(2);

        for bin in TOOLS {
            script(&dir, bin, "echo 'v2'");
        }
        assert_batch(&cache.get(false).await, true, "v1");
        assert_calls(2);
        assert_batch(&cache.get(true).await, false, "v2");
        assert_batch(&cache.get(false).await, false, "v2");
        assert_calls(3);
        fs::remove_dir_all(dir).unwrap();
    }
}
