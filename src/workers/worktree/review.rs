//! Read-only, assignment-scoped Git review. Only the preview is retained in memory.

use super::{git_text, inspect_git, is_issue_worktree};
use crate::core::model::{DiffFile, DiffHunk, DiffLine, DiffSnapshot};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const PATCH_LIMIT: usize = 128 * 1024;
const GIT_ERROR: &str = "Could not inspect this worktree";
const INVALID_PATCH: &str = "Could not read the Git patch";

#[derive(Debug, PartialEq, Eq)]
pub struct ReviewTarget {
    pub assignment_id: String,
    pub checkout: PathBuf,
    pub dir: PathBuf,
    pub branch: String,
}

impl ReviewTarget {
    /// Compare immutable PR objects. The live preview below also includes
    /// unstaged edits and may use a different base from the verified PR.
    pub(crate) async fn committed_patch(
        &self,
        base_oid: &str,
        head_oid: &str,
    ) -> Result<String, &'static str> {
        tokio::time::timeout(Duration::from_secs(15), async {
            if self.head_oid().await? != head_oid {
                return Err("The local branch no longer matches the verified PR");
            }
            let (patch, truncated) = preview(
                &self.dir,
                &[
                    "--no-replace-objects",
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--no-renames",
                    "--no-relative",
                    "--submodule=short",
                    "--unified=3",
                    &format!("{base_oid}...{head_oid}"),
                    "--",
                ],
                None,
            )
            .await?;
            if truncated {
                return Err("The PR diff exceeds the independent review limit");
            }
            Ok(patch)
        })
        .await
        .map_err(|_| "Git review timed out")?
    }

    pub async fn snapshot(&self) -> Result<DiffSnapshot, &'static str> {
        tokio::time::timeout(Duration::from_secs(15), self.read())
            .await
            .map_err(|_| "Git review timed out")?
    }

    /// Check the assignment's repository and branch without materializing a diff.
    pub(crate) async fn head_oid(&self) -> Result<String, &'static str> {
        if !self.checkout.join(".git").exists()
            || !is_issue_worktree(&self.dir, Some(&self.checkout), &self.branch).await
        {
            return Err("The worktree does not match the configured repository and ticket branch");
        }
        // Read the validated branch by name even if a checkout switches HEAD
        // between the ownership check and rev-parse.
        let reference = format!("refs/heads/{}", self.branch);
        git_text(&self.checkout, &["rev-parse", "--verify", &reference])
            .await
            .ok_or(GIT_ERROR)
    }

    async fn read(&self) -> Result<DiffSnapshot, &'static str> {
        let dir = &self.dir;
        let head_oid = self.head_oid().await?;
        let default_ref = git_text(dir, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])
            .await
            .unwrap_or_else(|| "refs/remotes/origin/main".to_owned());
        let base_oid = git_text(dir, &["merge-base", &default_ref, &head_oid])
            .await
            .ok_or("Could not find a merge base with the remote default branch")?;

        let mut revision = Sha256::new();
        for field in [&self.assignment_id, &base_oid, &head_oid] {
            revision.update(field.as_bytes());
            revision.update([0]);
        }
        // A single Git invocation pairs the exact paths and binary flags with
        // the patch, even when an agent is editing the worktree concurrently.
        let (mut files, truncated) =
            tracked_changes(dir, &[&base_oid], Some(&mut revision)).await?;
        let (untracked, names_truncated) = preview(
            dir,
            &["ls-files", "--others", "--exclude-standard", "-z", "--"],
            Some(&mut revision),
        )
        .await?;
        if git_text(dir, &["rev-parse", "--verify", "HEAD"])
            .await
            .as_ref()
            != Some(&head_oid)
            || !is_issue_worktree(dir, Some(&self.checkout), &self.branch).await
        {
            return Err("The worktree changed during review. Refresh and try again");
        }

        for path in complete_records(&untracked, '\0') {
            files.push(DiffFile {
                path: path.to_owned(),
                untracked: true,
                binary: false,
                additions: 0,
                deletions: 0,
                hunks: Vec::new(),
            });
        }
        Ok(DiffSnapshot {
            assignment_id: self.assignment_id.clone(),
            base_oid,
            head_oid,
            revision: revision
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            files,
            truncated: truncated || names_truncated,
        })
    }
}

// The review, checkpoint comparison and staged view share one bounded parser.
pub(super) async fn tracked_changes(
    dir: &Path,
    revisions: &[&str],
    revision: Option<&mut Sha256>,
) -> Result<(Vec<DiffFile>, bool), &'static str> {
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--no-relative",
        "--submodule=short",
        "--full-index",
        "--numstat",
        "-z",
        "--patch",
        "--unified=3",
    ];
    args.extend_from_slice(revisions);
    args.push("--");
    let (diff, truncated) = preview(dir, &args, revision).await?;
    Ok((parse_diff(&diff, truncated)?, truncated))
}

// For inline review, hash the entire stream, including blob IDs and any omitted tail.
// Bound both the patch and the separate list of untracked names.
async fn preview(
    dir: &Path,
    args: &[&str],
    revision: Option<&mut Sha256>,
) -> Result<(String, bool), &'static str> {
    let mut child = inspect_git(dir)
        .env("LC_ALL", "C")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "diff.suppressBlankEmpty=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| GIT_ERROR)?;
    let mut stdout = child.stdout.take().ok_or(GIT_ERROR)?;
    let mut digest = Sha256::new();
    let mut bytes = Vec::new();
    let mut buffer = [0; 16384];
    let mut truncated = false;
    loop {
        let n = stdout.read(&mut buffer).await.map_err(|_| GIT_ERROR)?;
        if n == 0 {
            break;
        }
        if revision.is_some() {
            digest.update(&buffer[..n]);
        }
        let keep = n.min(PATCH_LIMIT - bytes.len());
        bytes.extend_from_slice(&buffer[..keep]);
        truncated |= keep < n;
    }
    if !child.wait().await.map_err(|_| GIT_ERROR)?.success() {
        return Err(GIT_ERROR);
    }
    if let Some(revision) = revision {
        revision.update(digest.finalize());
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    truncated |= text.len() > PATCH_LIMIT;
    text.truncate(text.floor_char_boundary(PATCH_LIMIT));
    Ok((text, truncated))
}

// Do not expose a partial filename or patch line at the preview boundary.
fn complete_records(text: &str, separator: char) -> impl Iterator<Item = &str> {
    text.split_inclusive(separator)
        .filter_map(move |s| s.strip_suffix(separator))
}

fn parse_diff(diff: &str, truncated: bool) -> Result<Vec<DiffFile>, &'static str> {
    if diff.is_empty() {
        return Ok(Vec::new());
    }
    // With -z and rename detection disabled each numstat entry is
    // "added TAB removed TAB literal path NUL". Never split a quoted diff path.
    let (stats, patch) = match diff.split_once("\0\0") {
        Some((stats, patch)) => (&diff[..stats.len() + 1], patch),
        None if truncated => (diff, ""),
        None => return Err(INVALID_PATCH),
    };
    let mut files = Vec::new();
    for stat in complete_records(stats, '\0') {
        let mut fields = stat.splitn(3, '\t');
        let added = fields.next().ok_or(INVALID_PATCH)?;
        let removed = fields.next().ok_or(INVALID_PATCH)?;
        let path = fields.next().ok_or(INVALID_PATCH)?;
        files.push(DiffFile {
            path: path.to_owned(),
            untracked: false,
            binary: added == "-",
            additions: added.parse().unwrap_or_default(),
            deletions: removed.parse().unwrap_or_default(),
            hunks: Vec::new(),
        });
    }

    let mut remaining = files.iter_mut();
    let mut file: Option<&mut DiffFile> = None;
    let mut last_header = "";
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    for line in complete_records(patch, '\n') {
        if line.starts_with("diff --git ") {
            // A type change produces a deletion and an addition for one path.
            if line != last_header {
                file = Some(remaining.next().ok_or(INVALID_PATCH)?);
                last_header = line;
            }
            in_hunk = false;
            continue;
        }
        let file = file.as_deref_mut().ok_or(INVALID_PATCH)?;
        if let Some(ranges) = line.strip_prefix("@@ -") {
            let (from, to) = ranges.split_once(" +").ok_or(INVALID_PATCH)?;
            old = range_start(from)?;
            new = range_start(to)?;
            file.hunks.push(DiffHunk {
                header: line.to_owned(),
                lines: Vec::new(),
            });
            in_hunk = true;
        } else if in_hunk {
            let (has_old, has_new) = match line.as_bytes().first() {
                Some(b' ') => (true, true),
                Some(b'+') => (false, true),
                Some(b'-') => (true, false),
                Some(b'\\') => (false, false),
                _ => return Err(INVALID_PATCH),
            };
            file.hunks
                .last_mut()
                .ok_or(INVALID_PATCH)?
                .lines
                .push(DiffLine {
                    old_line: has_old.then_some(old),
                    new_line: has_new.then_some(new),
                    text: if has_old || has_new { &line[1..] } else { line }.to_owned(),
                });
            old += usize::from(has_old);
            new += usize::from(has_new);
        }
    }
    if !truncated && remaining.next().is_some() {
        return Err(INVALID_PATCH);
    }
    Ok(files)
}

fn range_start(range: &str) -> Result<usize, &'static str> {
    range
        .split([',', ' '])
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or(INVALID_PATCH)
}
