//! Private refs pin committed versions. Restoration only writes the worktree and index.

use super::inspect_git;
use super::review::{ReviewTarget, tracked_changes};
use crate::core::model::DiffFile;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const GIT_ERROR: &str = "Could not inspect the checkpoint worktree";
const STALE_HEAD: &str = "HEAD changed. Refresh and compare again";
const DIRTY: &str = "The worktree must be clean, including staged and untracked files";
// A restore needs the entire binary patch. Never apply a partial preview.
const PATCH_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCheckpoint {
    pub id: String,
    pub ticket_id: String,
    pub assignment_id: String,
    pub commit_oid: String,
    pub created_at: String,
    pub description: String,
}

fn git(dir: &Path) -> Command {
    let mut cmd = inspect_git(dir);
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

impl WorktreeCheckpoint {
    fn reference(&self) -> String {
        format!("refs/nexus/checkpoints/{}/{}", self.ticket_id, self.id)
    }

    pub(crate) async fn pin(&self, dir: &Path) -> Result<(), &'static str> {
        // An empty expected old OID requires a new ref, even on ID collision.
        git(dir)
            .args([
                "update-ref",
                "--no-deref",
                &self.reference(),
                &self.commit_oid,
                "",
            ])
            .status()
            .await
            .is_ok_and(|s| s.success())
            .then_some(())
            .ok_or("Could not save the checkpoint ref")
    }

    pub(crate) async fn unpin(&self, dir: &Path) {
        // Never follow a symbolic ref or delete a ref another process changed.
        let _ = git(dir)
            .args([
                "update-ref",
                "--no-deref",
                "-d",
                &self.reference(),
                &self.commit_oid,
            ])
            .status()
            .await;
    }

    async fn verify(&self, dir: &Path, head: &str) -> Result<(), &'static str> {
        let output = git(dir)
            .args(["show-ref", "--verify", "--hash", &self.reference()])
            .output()
            .await
            .map_err(|_| GIT_ERROR)?;
        if !output.status.success()
            || output.stdout.strip_suffix(b"\n") != Some(self.commit_oid.as_bytes())
        {
            return Err("The checkpoint ref is missing or changed");
        }
        if !git(dir)
            .args(["merge-base", "--is-ancestor", &self.commit_oid, head])
            .status()
            .await
            .is_ok_and(|s| s.success())
        {
            return Err("The checkpoint is not an ancestor of HEAD");
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub(crate) struct Comparison {
    pub files: Vec<DiffFile>,
    pub truncated: bool,
}

impl ReviewTarget {
    pub(crate) async fn checkpoint_state(&self) -> Result<(String, bool), &'static str> {
        let head = self.head_oid().await?;
        let status = git(&self.dir)
            .args([
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ])
            .output()
            .await
            .map_err(|_| GIT_ERROR)?;
        if !status.status.success() {
            return Err(GIT_ERROR);
        }
        Ok((head, status.stdout.is_empty()))
    }

    pub(crate) async fn clean_head(&self, expected: Option<&str>) -> Result<String, &'static str> {
        let (head, clean) = self.checkpoint_state().await?;
        if expected.is_some_and(|oid| oid != head) || self.head_oid().await? != head {
            return Err(STALE_HEAD);
        }
        if !clean {
            return Err(DIRTY);
        }
        Ok(head)
    }

    pub(crate) async fn compare(
        &self,
        head: &str,
        checkpoint: Option<&WorktreeCheckpoint>,
    ) -> Result<Comparison, &'static str> {
        let revisions = if let Some(saved) = checkpoint {
            saved.verify(&self.dir, head).await?;
            [head, saved.commit_oid.as_str()]
        } else {
            ["--cached", head]
        };
        let (files, truncated) = tracked_changes(&self.dir, &revisions, None).await?;
        if self.head_oid().await? != head {
            return Err(STALE_HEAD);
        }
        Ok(Comparison { files, truncated })
    }

    pub(crate) async fn check_restore(
        &self,
        saved: &WorktreeCheckpoint,
        expected_head: &str,
    ) -> Result<CheckedPatch, &'static str> {
        let head = self.clean_head(Some(expected_head)).await?;
        saved.verify(&self.dir, &head).await?;
        // Diff in the restore direction. Pin both endpoints to verified object IDs.
        let mut diff = git(&self.dir)
            .args([
                "diff",
                "--binary",
                "--full-index",
                "--unified=3",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-relative",
                "--submodule=short",
                "--ignore-submodules=none",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                &head,
                &saved.commit_oid,
                "--",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| GIT_ERROR)?;
        let mut patch = Vec::new();
        diff.stdout
            .take()
            .ok_or(GIT_ERROR)?
            .take(PATCH_LIMIT + 1)
            .read_to_end(&mut patch)
            .await
            .map_err(|_| GIT_ERROR)?;
        if patch.len() as u64 > PATCH_LIMIT {
            return Err("The binary restore patch exceeds 64 MiB");
        }
        if !diff.wait().await.map_err(|_| GIT_ERROR)?.success() {
            return Err("Could not generate the restore patch");
        }
        if patch.is_empty() {
            return Err("The checkpoint tree already matches HEAD");
        }
        apply(&self.dir, &patch, true).await?;
        // Comparison and validation can take time. Recheck before the write.
        self.clean_head(Some(&head)).await?;
        Ok(CheckedPatch {
            bytes: patch,
            commit_oid: saved.commit_oid.clone(),
        })
    }
}

pub(crate) struct CheckedPatch {
    bytes: Vec<u8>,
    commit_oid: String,
}

impl CheckedPatch {
    pub(crate) async fn stage(self, dir: &Path) -> Result<(), &'static str> {
        apply(dir, &self.bytes, false).await?;
        // Report success only for the complete saved tree, including binary
        // blobs, modes and deletions outside the bounded review preview.
        if !git(dir)
            .args([
                "diff-index",
                "--cached",
                "--quiet",
                "--ignore-submodules=none",
                &self.commit_oid,
                "--",
            ])
            .status()
            .await
            .is_ok_and(|s| s.success())
        {
            return Err(
                "Patch applied, but Git could not confirm the restored tree. Review the staged changes",
            );
        }
        Ok(())
    }
}

async fn apply(dir: &Path, patch: &[u8], check: bool) -> Result<(), &'static str> {
    let mut cmd = git(dir);
    cmd.arg("apply");
    if check {
        cmd.arg("--check");
    }
    let failed = "Git could not apply this checkpoint cleanly. Refresh the worktree";
    let mut child = cmd
        .args(["--index", "--whitespace=nowarn", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| failed)?;
    let mut stdin = child.stdin.take().ok_or(failed)?;
    let written = stdin.write_all(patch).await;
    drop(stdin);
    if !child.wait().await.map_err(|_| failed)?.success() || written.is_err() {
        return Err(failed);
    }
    Ok(())
}
