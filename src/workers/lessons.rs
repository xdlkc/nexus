//! Repository memory is derived only from completed tool outcomes and fixed
//! preflight checks. Report text and shell output are never used as guidance.

use super::driver::{
    WorkerTraceStep,
    observations::{CommandFamily, TraceDelta},
    read_worker_trace_records,
};
use super::preflight::PreflightCheck;
use crate::core::model::{AssignmentStatus, ReportStatus, Ticket};
use crate::infra::store::SqliteStore;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

const MAX_LESSONS: usize = 32;
const MAX_EVIDENCE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonCategory {
    Verification,
    WorkspacePrerequisite,
    GithubPublication,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLesson {
    pub fingerprint: String,
    pub repo: String,
    pub category: LessonCategory,
    pub guidance: String,
    pub evidence_assignment_ids: Vec<String>,
    pub successes: u32,
    pub failures: u32,
    pub muted: bool,
    pub updated_at: DateTime<Utc>,
}

pub(crate) fn valid_repo(repo: &str) -> bool {
    repo.len() <= 256 && crate::sop::Github::new("gh".into(), repo.into()).is_ok()
}

/// An inferred fallback must never override an explicit repository thread.
pub(crate) fn ticket_repo(ticket: &Ticket) -> Option<&str> {
    let repo = ticket.repo.as_deref().filter(|repo| valid_repo(repo))?;
    let thread = &ticket.origin_thread_key;
    let origin = thread
        .strip_prefix("github:issue:")
        .or_else(|| thread.strip_prefix("github:pr:"))
        .and_then(|key| key.split_once('#'))
        .or_else(|| thread.strip_prefix("web:repo:")?.split_once(':'));
    origin.is_none_or(|(name, _)| name == repo).then_some(repo)
}

fn valid_assignment(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

// A URL-safe repository prefix lets an idempotent mute address exactly one
// setting without scanning repositories. '~' is not a valid name component.
fn fingerprint(repo: &str, guidance: &str) -> String {
    let digest: String = Sha256::digest(guidance)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}~{digest}", repo.replace('/', "~"))
}

pub(crate) fn fingerprint_repo(id: &str) -> Option<String> {
    let (prefix, digest) = id.rsplit_once('~')?;
    let repo = prefix.replace('~', "/");
    (valid_repo(&repo) && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(repo)
}

fn rank(lessons: &mut [RepoLesson]) {
    // Recovered assignments first, then recurrence of the original failure.
    lessons.sort_by(|a, b| {
        b.successes
            .cmp(&a.successes)
            .then_with(|| b.failures.cmp(&a.failures))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });
}

fn decode(repo: &str, value: Option<Value>) -> anyhow::Result<Vec<RepoLesson>> {
    let mut lessons: Vec<RepoLesson> = value
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    anyhow::ensure!(
        lessons.len() <= MAX_LESSONS
            && lessons.iter().all(|lesson| {
                lesson.repo == repo
                    && lesson.fingerprint == fingerprint(repo, &lesson.guidance)
                    && lesson.evidence_assignment_ids.len() <= MAX_EVIDENCE
                    && lesson
                        .evidence_assignment_ids
                        .iter()
                        .all(|id| valid_assignment(id))
            }),
        "invalid repository lesson collection"
    );
    rank(&mut lessons);
    Ok(lessons)
}

pub fn list(store: &SqliteStore, repo: &str) -> anyhow::Result<Vec<RepoLesson>> {
    anyhow::ensure!(valid_repo(repo), "expected owner/repo");
    decode(repo, store.get_setting(&format!("lessons/{repo}"))?)
}

pub(crate) fn set_muted(
    store: &SqliteStore,
    repo: &str,
    id: &str,
    muted: bool,
) -> anyhow::Result<Option<RepoLesson>> {
    store.update_setting(
        &format!("lessons/{repo}"),
        &Utc::now().to_rfc3339(),
        |value| {
            let mut lessons = decode(repo, value)?;
            let Some(lesson) = lessons.iter_mut().find(|l| l.fingerprint == id) else {
                return Ok((None, None));
            };
            // Changing visibility is not new recovery evidence.
            lesson.muted = muted;
            let result = lesson.clone();
            Ok((Some(serde_json::to_value(lessons)?), Some(result)))
        },
    )
}

/// Capture only the binding and terminal metadata under the engine lock.
/// A replacement, stop or progress report is not a completed trajectory.
pub struct CompletedTrajectory {
    repo: String,
    ticket_id: String,
    assignment_id: String,
    ended_at: DateTime<Utc>,
    previous_blocked: Option<String>,
    verified_pr: bool,
    continuation: bool,
}

impl CompletedTrajectory {
    pub fn from_ticket(ticket: &Ticket, assignment_id: &str) -> Option<Self> {
        let repo = ticket_repo(ticket)?;
        if ticket.ended.as_ref().is_some_and(|end| end.by_person_stop)
            || !valid_assignment(assignment_id)
        {
            return None;
        }
        let index = ticket
            .assignments
            .iter()
            .position(|a| a.id == assignment_id)?;
        let assignment = &ticket.assignments[index];
        let report = assignment.latest_report.as_ref()?;
        if assignment.ticket_id != ticket.id
            || assignment.status != AssignmentStatus::Ended
            || assignment.interrupted_by_restart
            || matches!(
                report.status,
                ReportStatus::Progress | ReportStatus::Dropped
            )
        {
            return None;
        }
        let previous_blocked = index
            .checked_sub(1)
            .map(|i| &ticket.assignments[i])
            .filter(|a| {
                a.ticket_id == ticket.id
                    && valid_assignment(&a.id)
                    && !a.interrupted_by_restart
                    && a.status == AssignmentStatus::Ended
                    && a.latest_report
                        .as_ref()
                        .is_some_and(|r| r.status == ReportStatus::Blocked)
            })
            .map(|a| a.id.clone());
        Some(Self {
            repo: repo.into(),
            ticket_id: ticket.id.clone(),
            assignment_id: assignment_id.into(),
            ended_at: assignment.ended_at.as_deref()?.parse().ok()?,
            previous_blocked,
            // Issue delivery replaces the reported URL with the verified PR
            // at this worktree's HEAD before finalizing the assignment.
            verified_pr: ticket.github_issue().is_some()
                && report.status == ReportStatus::Ready
                && report.pull_request_url.is_some(),
            continuation: assignment.automatic_continuation,
        })
    }

    pub fn record(&self, store: &SqliteStore, state_dir: &Path) -> anyhow::Result<()> {
        let mut observations = Observations::default();
        if let Some(previous) = &self.previous_blocked {
            // The prior assignment may have passed one check and then failed
            // another. Only a retry of the actual blocker is a recovery.
            observations.previous_check = read_worker_trace_records(state_dir, previous)
                .filter(|(_, step)| step.ticket_id == self.ticket_id)
                .take_while(|(_, step)| step.kind == "preflight")
                .filter_map(|(_, step)| PreflightCheck::observed(&step.detail))
                .find_map(|(check, passed)| (!passed).then_some(check));
        }
        for (cursor, step) in read_worker_trace_records(state_dir, &self.assignment_id) {
            if step.ticket_id == self.ticket_id {
                observations.observe(&step, cursor);
            }
        }
        let continued = self.verified_pr && self.continuation && self.previous_blocked.is_some();
        if continued || (self.verified_pr && observations.publication_failures > 0) {
            observations.published();
        }
        if observations.lessons.is_empty() {
            return Ok(());
        }
        store.update_setting(
            &format!("lessons/{}", self.repo),
            &self.ended_at.to_rfc3339(),
            |value| {
                let mut lessons = decode(&self.repo, value)?;
                let mut changed = false;
                for finding in observations.lessons {
                    let prior_failure = finding.failures == 0
                        || (continued && finding.category == LessonCategory::GithubPublication);
                    changed |= self.merge(&mut lessons, finding, prior_failure);
                }
                if !changed {
                    return Ok((None, ()));
                }
                if lessons.len() > MAX_LESSONS {
                    // Retain mute preferences even when newer lessons displace old ones.
                    rank(&mut lessons);
                    lessons.sort_by_key(|l| !l.muted);
                    lessons.truncate(MAX_LESSONS);
                }
                Ok((Some(serde_json::to_value(lessons)?), ()))
            },
        )
    }

    fn merge(&self, lessons: &mut Vec<RepoLesson>, finding: Finding, prior_failure: bool) -> bool {
        let id = fingerprint(&self.repo, &finding.guidance);
        let lesson = match lessons.iter_mut().find(|l| l.fingerprint == id) {
            Some(lesson) => lesson,
            None => {
                lessons.push(RepoLesson {
                    fingerprint: id,
                    repo: self.repo.clone(),
                    category: finding.category,
                    guidance: finding.guidance,
                    evidence_assignment_ids: vec![],
                    successes: 0,
                    failures: 0,
                    muted: false,
                    updated_at: self.ended_at,
                });
                lessons.last_mut().unwrap()
            }
        };
        let evidence = &mut lesson.evidence_assignment_ids;
        // The immutable completion timestamp also guards against replay of an
        // old assignment after its link has aged out of the bounded window.
        if evidence.contains(&self.assignment_id)
            || (evidence.len() == MAX_EVIDENCE && self.ended_at <= lesson.updated_at)
        {
            return false;
        }
        if prior_failure
            && let Some(previous) = &self.previous_blocked
            && !evidence.contains(previous)
        {
            evidence.insert(0, previous.clone());
            lesson.failures = lesson.failures.saturating_add(1);
        }
        evidence.insert(0, self.assignment_id.clone());
        evidence.truncate(MAX_EVIDENCE);
        lesson.successes = lesson
            .successes
            .saturating_add(u32::from(finding.recovered));
        lesson.failures = lesson.failures.saturating_add(finding.failures);
        lesson.updated_at = lesson.updated_at.max(self.ended_at);
        true
    }
}

struct Finding {
    category: LessonCategory,
    guidance: String,
    failures: u32,
    recovered: bool,
}

#[derive(Default)]
struct Observations {
    failed_check: Option<(&'static str, u32)>,
    missing_tool: Option<&'static str>,
    installed_web: bool,
    publication_failures: u32,
    pr_failed: bool,
    previous_check: Option<PreflightCheck>,
    lessons: Vec<Finding>,
}

// A passing web build after a failed Rust test is not a recovery. A generic
// make target can wrap any of the repository's toolchains.
fn alternative(failed: &str, passed: &str) -> bool {
    fn suite(check: &str) -> &str {
        match check {
            "pytest" | "unittest" => "python",
            "go test" => "go",
            check if check.starts_with("cargo ") => "rust",
            _ => "web",
        }
    }
    failed != passed
        && (failed == "make test" || passed == "make test" || suite(failed) == suite(passed))
}

fn missing_tool_guidance(check: &'static str) -> String {
    format!("Check the required tools and PATH before running `{check}` (previous exit 127).")
}

impl Observations {
    fn observe(&mut self, step: &WorkerTraceStep, cursor: u64) {
        if step.kind == "preflight" {
            self.preflight(&step.detail);
            return;
        }
        if step.kind != "tool_result" {
            return;
        }
        let Some(delta) = TraceDelta::from_step(step, cursor) else {
            return;
        };
        let (Some(family), Some(code)) = (delta.family, delta.exit_code) else {
            return;
        };
        match family {
            CommandFamily::Check(check) if code != 0 => {
                let count = self
                    .failed_check
                    .filter(|(last, _)| *last == check)
                    .map_or(1, |(_, n)| n.saturating_add(1));
                self.failed_check = Some((check, count));
                self.installed_web = false;
                if code == 127 {
                    self.missing_tool = Some(check);
                    self.add(
                        LessonCategory::WorkspacePrerequisite,
                        missing_tool_guidance(check),
                        1,
                        false,
                    );
                }
            }
            CommandFamily::Check(check) => {
                if self.missing_tool == Some(check) {
                    self.missing_tool = None;
                    self.add(
                        LessonCategory::WorkspacePrerequisite,
                        missing_tool_guidance(check),
                        0,
                        true,
                    );
                }
                let Some((failed, count)) = self.failed_check.take() else {
                    return;
                };
                if alternative(failed, check) {
                    self.add(LessonCategory::Verification,
                        format!("After `{failed}` failed, `{check}` passed. Use it for diagnosis and rerun the required checks."),
                        count, true);
                } else if failed == check
                    && self.installed_web
                    && check
                        .strip_prefix("cd web && ")
                        .unwrap_or(check)
                        .starts_with("npm ")
                {
                    self.add(LessonCategory::WorkspacePrerequisite,
                        format!("Check installed web dependencies before `{check}`. A retry passed after dependency setup."),
                        count, true);
                }
            }
            CommandFamily::InstallWeb => self.installed_web = code == 0,
            CommandFamily::Push | CommandFamily::CreatePr if code != 0 => {
                self.publication_failures = self.publication_failures.saturating_add(1);
                self.pr_failed |= family == CommandFamily::CreatePr;
            }
            // A successful push alone cannot resolve a failed PR creation.
            CommandFamily::Push if self.pr_failed => {}
            CommandFamily::Push | CommandFamily::CreatePr if self.publication_failures > 0 => {
                self.published()
            }
            _ => {}
        }
    }

    fn published(&mut self) {
        self.add(LessonCategory::GithubPublication,
            "After a publication failure, check the push remote and branch, then use `gh-agent pr list` to verify the PR head before retrying publication.".into(),
            self.publication_failures, true);
        self.publication_failures = 0;
        self.pr_failed = false;
    }

    fn preflight(&mut self, detail: &str) {
        let Some((check, passed)) = PreflightCheck::observed(detail) else {
            return;
        };
        if passed && self.previous_check != Some(check) {
            return;
        }
        let guidance = match check {
            PreflightCheck::Manifest(path) => format!("Check that `{path}` exists and is valid in this worktree before verification."),
            PreflightCheck::Probe(tool) => format!("Check that `{tool} --version` works on the worker's PATH before verification."),
            PreflightCheck::CargoMetadata => "Check the Rust toolchain and Cargo.lock consistency with `cargo metadata --locked --format-version 1`.".into(),
            PreflightCheck::BootstrapWeb => "Check the web lockfile and dependency setup before running `cd web && npm run build`.".into(),
        };
        self.add(
            LessonCategory::WorkspacePrerequisite,
            guidance,
            u32::from(!passed),
            passed,
        );
    }

    fn add(&mut self, category: LessonCategory, guidance: String, failures: u32, recovered: bool) {
        if let Some(found) = self.lessons.iter_mut().find(|f| f.guidance == guidance) {
            found.failures = found.failures.saturating_add(failures);
            found.recovered |= recovered;
        } else {
            self.lessons.push(Finding {
                category,
                guidance,
                failures,
                recovered,
            });
        }
    }
}
