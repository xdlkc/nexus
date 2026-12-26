pub mod evidence;

use super::approval::{
    ApprovalCheck, ApprovalRequest, ApprovalStatus, PathEvidence, ReleaseRiskPolicy,
};
use super::{Execution, Executor, Node, RepositoryFeatures};
use anyhow::{Context, Result, bail, ensure};
use evidence::{CheckOutcome, classify_checks};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;
use tokio::process::Command;

const RELEASE_WORKFLOW: &str = ".github/workflows/release.yml";

#[derive(PartialEq, Eq)]
pub struct Github {
    executable: PathBuf,
    repo: String,
}

impl Github {
    pub fn new(executable: PathBuf, repo: String) -> Result<Self> {
        let valid_component = |component: &str| {
            !component.is_empty()
                && !matches!(component, "." | "..")
                && component
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        };
        ensure!(
            repo.split_once('/')
                .is_some_and(|(owner, name)| valid_component(owner) && valid_component(name)),
            "repository must be a GitHub owner/name"
        );
        Ok(Self { executable, repo })
    }

    pub async fn features(&self) -> Result<RepositoryFeatures> {
        let metadata: Option<Value> = self
            .get_optional(&format!("contents/{RELEASE_WORKFLOW}"), &[])
            .await?;
        let Some(metadata) = metadata else {
            return Ok(RepositoryFeatures::default());
        };
        let commit = metadata["sha"]
            .as_str()
            .context("missing release workflow blob SHA")?;
        ensure!(valid_sha(commit), "invalid release workflow blob SHA");
        let source = self
            .raw(
                &[
                    "api",
                    "--hostname",
                    "github.com",
                    "-H",
                    "Accept: application/vnd.github.raw+json",
                    &format!("repos/{}/git/blobs/{commit}", self.repo),
                ],
                false,
            )
            .await?;
        Ok(RepositoryFeatures::from_release_workflow(&source))
    }

    async fn raw(&self, args: &[&str], download: bool) -> Result<String> {
        let out = self.call(args, download).await?;
        ensure!(
            out.status.success(),
            "GitHub command {} failed: {}",
            args[0],
            error_message(&out)
        );
        String::from_utf8(out.stdout).context("GitHub CLI returned non-UTF-8 output")
    }

    async fn pr_view<T: DeserializeOwned>(&self, number: u64, fields: &str) -> Result<T> {
        let number = number.to_string();
        let args = [
            "pr", "view", &number, "--repo", &self.repo, "--json", fields,
        ];
        decode(&self.raw(&args, false).await?)
    }

    async fn release_paths(&self, number: u64) -> Result<PathEvidence> {
        // The REST files endpoint includes previous_filename for renames.
        // Bound the read to one page and escalate if it cannot cover the PR.
        let pr: Value = self.pr_view(number, "url,changedFiles").await?;
        ensure!(
            pr["url"]
                .as_str()
                .is_some_and(|url| url.eq_ignore_ascii_case(&self.pr_url(number))),
            "unexpected PR for release evidence"
        );
        let files: Vec<Value> = self
            .get(&format!("pulls/{number}/files"), &["-f", "per_page=100"])
            .await?;
        let mut incomplete = pr["changedFiles"].as_u64() != Some(files.len() as u64);
        let mut paths = BTreeSet::new();
        for file in &files {
            let name = file["filename"].as_str().unwrap_or_default();
            incomplete |=
                name.split('/').any(|part| matches!(part, "" | "." | "..")) || !paths.insert(name);
            incomplete |= match file["status"].as_str() {
                Some("added" | "removed" | "modified" | "changed") => false,
                Some("renamed" | "copied") => {
                    file["previous_filename"].as_str().is_none_or(str::is_empty)
                }
                _ => true,
            };
        }
        paths.extend(
            files
                .iter()
                .filter_map(|file| file["previous_filename"].as_str()),
        );
        Ok(PathEvidence {
            paths: paths.into_iter().map(str::to_owned).collect(),
            incomplete,
        })
    }

    async fn call(&self, args: &[&str], download: bool) -> Result<Output> {
        let limit = if download { 300 } else { 30 };
        let mut child = Command::new(&self.executable);
        child
            .kill_on_drop(true)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_HOST", "github.com")
            .args(args);
        tokio::time::timeout(Duration::from_secs(limit), child.output())
            .await
            .context("GitHub command timed out")?
            .context("could not start GitHub CLI")
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[&str]) -> Result<T> {
        let path = if path.is_empty() {
            format!("repos/{}", self.repo)
        } else {
            format!("repos/{}/{path}", self.repo)
        };
        let mut args = vec!["api", "--hostname", "github.com", "--method", "GET", &path];
        args.extend(query);
        decode(&self.raw(&args, false).await?)
    }

    async fn get_optional<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[&str],
    ) -> Result<Option<T>> {
        let path = format!("repos/{}/{path}", self.repo);
        let mut args = vec!["api", "--hostname", "github.com", "--method", "GET", &path];
        args.extend(query);
        let out = self.call(&args, false).await?;
        if out.status.success() {
            return Ok(Some(
                serde_json::from_slice(&out.stdout).context("invalid GitHub API JSON")?,
            ));
        }
        let err = error_message(&out);
        if err.contains("(HTTP 404)") {
            return Ok(None);
        }
        bail!("GitHub API lookup failed: {err}")
    }

    async fn file_at(&self, path: &str, commit: &str) -> Result<String> {
        self.raw(
            &[
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "-H",
                "Accept: application/vnd.github.raw+json",
                &format!("repos/{}/contents/{path}", self.repo),
                "-f",
                &format!("ref={commit}"),
            ],
            false,
        )
        .await
    }

    async fn release(&self, tag: &str) -> Result<Option<Release>> {
        let out = self
            .call(
                &[
                    "release",
                    "view",
                    tag,
                    "--repo",
                    &self.repo,
                    "--json",
                    "tagName,isDraft,url,assets",
                ],
                false,
            )
            .await?;
        if out.status.success() {
            let release: Release =
                serde_json::from_slice(&out.stdout).context("invalid release response")?;
            ensure!(
                release.tag_name == tag,
                "release did not match the requested tag"
            );
            return Ok(Some(release));
        }
        let err = error_message(&out);
        if err.eq_ignore_ascii_case("release not found") {
            return Ok(None);
        }
        bail!("release lookup failed: {err}")
    }

    async fn tag_commit(&self, tag: &str) -> Result<Option<String>> {
        let refs: Vec<GitRef> = self
            .get(&format!("git/matching-refs/tags/{tag}"), &[])
            .await?;
        let name = format!("refs/tags/{tag}");
        let Some(reference) = refs.into_iter().find(|candidate| candidate.name == name) else {
            return Ok(None);
        };
        let mut object = reference.object;
        for _ in 0..4 {
            ensure!(valid_sha(&object.sha), "invalid tag object SHA");
            match object.kind.as_str() {
                "commit" => return Ok(Some(object.sha)),
                "tag" => {
                    let annotated: Value =
                        self.get(&format!("git/tags/{}", object.sha), &[]).await?;
                    object = serde_json::from_value(annotated["object"].clone())?;
                }
                _ => bail!("tag does not point to a commit"),
            }
        }
        bail!("tag nesting is too deep")
    }

    async fn contains_commit(&self, ancestor: &str, commit: &str) -> Result<()> {
        ensure!(
            valid_sha(ancestor) && valid_sha(commit),
            "invalid GitHub commit SHA"
        );
        if ancestor == commit {
            return Ok(());
        }
        let comparison: Value = self
            .get(&format!("compare/{ancestor}...{commit}"), &[])
            .await?;
        ensure!(
            matches!(comparison["status"].as_str(), Some("ahead" | "identical")),
            "commit {commit} does not include required commit {ancestor}"
        );
        Ok(())
    }
}

fn decode<T: DeserializeOwned>(content: &str) -> Result<T> {
    serde_json::from_str(content).context("invalid GitHub CLI JSON")
}

fn error_message(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .trim()
        .chars()
        .take(360)
        .collect()
}

pub(super) fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn valid_tag(tag: &str) -> bool {
    if tag.len() > 48 {
        return false;
    }
    let Some(version) = tag.strip_prefix('v') else {
        return false;
    };
    let parts: Vec<_> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[derive(Deserialize)]
struct GitRef {
    #[serde(rename = "ref")]
    name: String,
    object: GitObject,
}

#[derive(Deserialize)]
struct GitObject {
    #[serde(rename = "type")]
    kind: String,
    sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    tag_name: String,
    is_draft: bool,
    url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Asset {
    id: String,
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    state: String,
    url: String,
    is_draft: bool,
    base_ref_name: String,
    merge_commit: Option<MergeCommit>,
    closing_issues_references: Vec<IssueReference>,
    status_check_rollup: Vec<Check>,
}

#[derive(Deserialize)]
struct MergeCommit {
    oid: String,
}

#[derive(Deserialize)]
struct IssueReference {
    number: u64,
    repository: IssueRepository,
}

impl IssueReference {
    fn matches(&self, repo: &str, issue: u64) -> bool {
        self.number == issue
            && format!("{}/{}", self.repository.owner.login, self.repository.name)
                .eq_ignore_ascii_case(repo)
    }
}

#[derive(Deserialize)]
struct IssueRepository {
    name: String,
    owner: IssueOwner,
}

#[derive(Deserialize)]
struct IssueOwner {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    name: Option<String>,
    workflow_name: Option<String>,
    context: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowRun {
    head_sha: String,
    head_branch: String,
    status: String,
    conclusion: String,
    url: String,
}

pub struct Input {
    pub issue: Option<u64>,
    pub pr: Option<u64>,
    pub tag: Option<String>,
}

pub struct GithubExecutor {
    github: Github,
    input: Input,
    daemon: String,
    audit_dir: PathBuf,
    release_commit: Option<String>,
    release_policy: Option<ReleaseRiskPolicy>,
}

impl GithubExecutor {
    pub fn new(github: Github, input: Input, daemon: String, audit_dir: PathBuf) -> Self {
        Self {
            github,
            input,
            daemon,
            audit_dir,
            release_commit: None,
            release_policy: None,
        }
    }

    pub fn with_release_policy(mut self, policy: ReleaseRiskPolicy) -> Self {
        self.release_policy = Some(policy);
        self
    }

    fn issue_number(&self) -> Result<u64> {
        self.input
            .issue
            .filter(|number| *number > 0)
            .context("this node requires --issue NUMBER")
    }

    fn pr_number(&self) -> Result<u64> {
        self.input
            .pr
            .filter(|number| *number > 0)
            .context("this node requires --pr NUMBER")
    }

    fn tag(&self) -> Result<&str> {
        self.input
            .tag
            .as_deref()
            .filter(|tag| valid_tag(tag))
            .context("release nodes require --tag vMAJOR.MINOR.PATCH")
    }

    async fn pr(&self) -> Result<PullRequest> {
        let pr: PullRequest = self.github.pr_view(
            self.pr_number()?,
            "state,url,isDraft,baseRefName,mergeCommit,closingIssuesReferences,statusCheckRollup",
        ).await?;
        if let Some(issue) = self.input.issue {
            ensure!(
                pr.closing_issues_references
                    .iter()
                    .any(|reference| reference.matches(&self.github.repo, issue)),
                "PR does not close the specified issue in this repository"
            );
        }
        Ok(pr)
    }

    async fn issue(&self) -> Result<Value> {
        let issue: Value = self
            .github
            .get(&format!("issues/{}", self.issue_number()?), &[])
            .await?;
        ensure!(
            issue.get("pull_request").is_none(),
            "the specified number is a pull request, not an issue"
        );
        Ok(issue)
    }

    async fn inspect_issue(&self) -> Result<Execution> {
        let issue = self.issue().await?;
        let state = issue["state"].as_str().context("issue state missing")?;
        let url = issue["html_url"].as_str().context("issue URL missing")?;
        Ok(Execution::Completed(format!("{state}: {url}")))
    }

    async fn deliver_pr(&mut self) -> Result<Execution> {
        if self.input.pr.is_some() {
            let pr = self.pr().await?;
            ensure!(
                matches!(pr.state.as_str(), "OPEN" | "MERGED"),
                "the linked PR is closed without merging"
            );
            return Ok(Execution::Completed(pr.url));
        }
        let issue = self.issue().await?;
        let result = self.ticket(issue["state"] == "open").await?;
        let id = result["ticket_id"]
            .as_str()
            .context("missing Nexus ticket ID")?;
        if let Some(number) = result["pr_number"].as_u64() {
            self.input.pr = Some(number);
            let pr = self.pr().await?;
            ensure!(
                matches!(pr.state.as_str(), "OPEN" | "MERGED"),
                "the linked PR is closed without merging"
            );
            Ok(Execution::Completed(format!("{id}: {}", pr.url)))
        } else if result["waiting"].as_bool() == Some(true) {
            Ok(Execution::Waiting(format!(
                "{id}: waiting for the Worker to deliver a verified PR"
            )))
        } else {
            bail!(
                "{id}: previous assignment stopped without a verified PR; review or reopen the ticket first"
            )
        }
    }

    fn sop_post(&self, path: &str) -> Result<reqwest::RequestBuilder> {
        let mut base = reqwest::Url::parse(&self.daemon).context("invalid Nexus daemon address")?;
        ensure!(
            base.scheme() == "http"
                && base.username().is_empty()
                && base.password().is_none()
                && base.path() == "/"
                && base.query().is_none()
                && base.fragment().is_none()
                && base
                    .host_str()
                    .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "[::1]")),
            "SOP dispatch requires a loopback daemon"
        );
        base.set_path(path);
        Ok(reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()?
            .post(base))
    }

    async fn ticket(&self, start: bool) -> Result<Value> {
        let issue_number = self.issue_number()?;
        let result: Value = self
            .sop_post("/api/sop/issues")?
            .json(&json!({ "repo": self.github.repo, "number": issue_number, "start": start }))
            .send()
            .await
            .context("could not reach the Nexus daemon")?
            .json()
            .await
            .context("invalid Nexus SOP response")?;
        ensure!(
            result["ok"].as_bool() == Some(true),
            "{}",
            result["error"]
                .as_str()
                .unwrap_or("Nexus rejected the issue")
        );
        Ok(result)
    }

    async fn resolve_issue_pr(&mut self) -> Result<()> {
        if self.input.pr.is_none() {
            self.input.pr = Some(
                self.ticket(false).await?["pr_number"]
                    .as_u64()
                    .context("no linked PR; run deliver-pr first or supply --pr")?,
            );
        }
        Ok(())
    }

    async fn verify_pr(&self) -> Result<Execution> {
        let pr = self.pr().await?;
        ensure!(
            matches!(pr.state.as_str(), "OPEN" | "MERGED"),
            "the PR is closed without merging"
        );
        if pr.is_draft {
            return Ok(Execution::Waiting(format!(
                "PR is still a draft: {}",
                pr.url
            )));
        }
        match classify_checks(pr.status_check_rollup).outcome {
            CheckOutcome::Missing => bail!("no checks are reported for this PR"),
            CheckOutcome::Failed => bail!("a PR check failed: {}", pr.url),
            CheckOutcome::Pending => Ok(Execution::Waiting(format!(
                "PR checks are not finished: {}",
                pr.url
            ))),
            CheckOutcome::Success => Ok(Execution::Completed(format!(
                "PR checks passed: {}",
                pr.url
            ))),
        }
    }

    async fn wait_merge(&self) -> Result<Execution> {
        let pr = self.pr().await?;
        match pr.state.as_str() {
            "MERGED" => Ok(Execution::Completed(format!("merged: {}", pr.url))),
            "OPEN" => Ok(Execution::Waiting(format!("awaiting merge: {}", pr.url))),
            _ => bail!("PR closed without merging: {}", pr.url),
        }
    }

    async fn release_context(&mut self, require_tag: bool) -> Result<(String, bool)> {
        let tag = self.tag()?.to_owned();
        let repo: Value = self.github.get("", &[]).await?;
        let base = repo["default_branch"]
            .as_str()
            .context("default branch missing")?;
        let pr = self.pr().await?;
        ensure!(
            pr.state == "MERGED" && pr.base_ref_name == base,
            "release requires a PR merged into the default branch"
        );
        let merge = pr
            .merge_commit
            .context("merged PR has no merge commit")?
            .oid;
        let head: GitRef = self
            .github
            .get(&format!("git/ref/heads/{base}"), &[])
            .await?;
        let head = head.object.sha;
        let tagged = self.github.tag_commit(&tag).await?;
        if tagged.is_none() && !require_tag {
            // A redirected repository name must not bypass its canonical policy.
            ensure!(
                pr.url
                    .eq_ignore_ascii_case(&self.github.pr_url(self.pr_number()?))
                    && repo["full_name"]
                        .as_str()
                        .is_none_or(|name| name.eq_ignore_ascii_case(&self.github.repo)),
                "use the canonical repository and PR for tag creation"
            );
        }
        ensure!(
            !require_tag || tagged.is_some(),
            "missing tag {tag}; run push-tag explicitly first"
        );
        let commit = match (&self.release_commit, &tagged) {
            (Some(pinned), Some(tagged)) => {
                ensure!(pinned == tagged, "tag changed during this SOP execution");
                pinned.clone()
            }
            (Some(pinned), None) => pinned.clone(),
            (None, Some(tagged)) => tagged.clone(),
            (None, None) => head.clone(),
        };
        self.github.contains_commit(&merge, &commit).await?;
        self.github.contains_commit(&commit, &head).await?;
        let workflow = self.github.file_at(RELEASE_WORKFLOW, &commit).await?;
        ensure!(
            RepositoryFeatures::from_release_workflow(&workflow).macos_draft_release,
            "release commit does not use the supported macOS draft workflow"
        );
        self.release_commit = Some(commit.clone());
        Ok((commit, tagged.is_some()))
    }

    async fn check_version(&self, commit: &str) -> Result<()> {
        let expected = self.tag()?.trim_start_matches('v');
        let marker = "<key>CFBundleShortVersionString</key>";
        let native_file = format!("contents/native/Info.plist");
        let reference = format!("ref={commit}");
        let has_native = self
            .github
            .get_optional::<Value>(&native_file, &["-f", &reference])
            .await?
            .is_some();
        let path = if has_native {
            "native/Info.plist"
        } else {
            "Info.plist"
        };
        let plist = self.github.file_at(path, commit).await?;
        let version = plist
            .split_once(marker)
            .and_then(|(_, rest)| rest.trim_start().strip_prefix("<string>"))
            .and_then(|rest| rest.split_once("</string>").map(|(value, _)| value.trim()))
            .context("release plist has no supported short version")?;
        ensure!(
            version == expected,
            "plist version {version} does not match tag v{expected}"
        );
        if self
            .github
            .get_optional::<Value>("contents/package.json", &["-f", &reference])
            .await?
            .is_some()
        {
            let package: Value = decode(&self.github.file_at("package.json", commit).await?)?;
            ensure!(
                package["version"].as_str() == Some(expected),
                "package.json version does not match tag v{expected}"
            );
        }
        Ok(())
    }

    async fn tag_approval(&self, tag: &str, commit: &str) -> Result<Option<ApprovalRequest>> {
        let Some(policy) = &self.release_policy else {
            return Ok(None);
        };
        policy.validate()?;
        let pr = self.pr_number()?;
        let evidence = if policy.protected_path_prefixes.is_empty() {
            None
        } else {
            // Lookup failures are incomplete evidence, never a clean result.
            self.github.release_paths(pr).await.ok()
        };
        let reasons = policy.risk_reasons(evidence.as_ref());
        if reasons.is_empty() {
            return Ok(None);
        }
        let check = ApprovalCheck {
            repo: self.github.repo.clone(),
            pr,
            tag: tag.to_owned(),
            commit_oid: commit.to_owned(),
            evidence,
        };
        #[derive(Deserialize)]
        struct Reply {
            ok: bool,
            approval: ApprovalRequest,
        }
        let response = self
            .sop_post("/api/sop/approvals")?
            .json(&check)
            .send()
            .await
            .context("could not reach the Nexus approval service")?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Nexus approval check failed ({})",
            response.status()
        );
        let reply: Reply = response
            .json()
            .await
            .context("invalid Nexus approval response")?;
        let request = reply.approval;
        ensure!(
            reply.ok && check.matches(&request) && request.risk_reasons == reasons,
            "approval does not match this release"
        );
        if request.status == ApprovalStatus::Consumed {
            ensure!(
                request.expires_at > chrono::Utc::now()
                    && request.consumed_at.is_some()
                    && request.decided_at.is_some()
                    && request.decided_at <= request.consumed_at
                    && request
                        .decided_by
                        .as_ref()
                        .is_some_and(|actor| policy.authorized_reviewers.contains(actor)),
                "expired or unauthorized release approval"
            );
        }
        Ok(Some(request))
    }

    async fn push_tag(&mut self) -> Result<Execution> {
        let (commit, exists) = self.release_context(false).await?;
        self.check_version(&commit).await?;
        let tag = self.tag()?;
        let mut audit = String::new();
        if !exists {
            if let Some(request) = self.tag_approval(tag, &commit).await? {
                if request.status != ApprovalStatus::Consumed {
                    return Ok(Execution::Waiting(format!(
                        "push-tag {tag} at {commit} requires approval {} ({:?}): {}",
                        request.id,
                        request.status,
                        request.risk_reasons.join(", ")
                    )));
                }
                audit = format!(" (approval {})", request.id);
            }
            self.github
                .raw(
                    &[
                        "api",
                        "--hostname",
                        "github.com",
                        "--method",
                        "POST",
                        &format!("repos/{}/git/refs", self.github.repo),
                        "-f",
                        &format!("ref=refs/tags/{tag}"),
                        "-f",
                        &format!("sha={commit}"),
                    ],
                    false,
                )
                .await?;
            ensure!(
                self.github.tag_commit(tag).await?.as_deref() == Some(commit.as_str()),
                "new tag could not be verified"
            );
        }
        Ok(Execution::Completed(format!(
            "{tag} points to {commit}{audit}"
        )))
    }

    async fn draft_after_ci(&mut self) -> Result<Option<Release>> {
        let (commit, _) = self.release_context(true).await?;
        self.check_version(&commit).await?;
        let tag = self.tag()?;
        let runs: Vec<WorkflowRun> = decode(
            &self
                .github
                .raw(
                    &[
                        "run",
                        "list",
                        "--repo",
                        &self.github.repo,
                        "--workflow",
                        "release.yml",
                        "--branch",
                        tag,
                        "--commit",
                        &commit,
                        "--event",
                        "push",
                        "--limit",
                        "15",
                        "--json",
                        "headSha,headBranch,status,conclusion,url",
                    ],
                    false,
                )
                .await?,
        )?;
        let Some(workflow) = runs
            .into_iter()
            .find(|workflow| workflow.head_sha == commit && workflow.head_branch == tag)
        else {
            return Ok(None);
        };
        if workflow.status != "completed" {
            return Ok(None);
        }
        ensure!(
            workflow.conclusion == "success",
            "tag workflow did not succeed: {}",
            workflow.url
        );
        self.github.release(tag).await
    }

    async fn verify_release_artifacts(&self, release: &Release) -> Result<()> {
        let expected: BTreeSet<_> = release
            .assets
            .iter()
            .map(|asset| asset.name.as_str())
            .collect();
        ensure!(
            expected.len() == release.assets.len(),
            "duplicate release asset names"
        );
        ensure!(
            expected.contains("SHA256SUMS")
                && expected.iter().any(|name| name.ends_with(".zip"))
                && expected.iter().any(|name| name.ends_with(".dmg")),
            "release requires ZIP, DMG and SHA256SUMS assets"
        );
        ensure!(
            expected.iter().all(|asset| safe_filename(asset)),
            "invalid release asset name"
        );
        let dir = self.audit_dir.with_extension("assets");
        std::fs::create_dir(&dir).context("could not create an isolated artifact directory")?;
        let result = async {
            let tag = self.tag()?;
            let path = dir.to_str().context("non-UTF-8 artifact directory")?;
            self.github
                .raw(
                    &[
                        "release",
                        "download",
                        tag,
                        "--repo",
                        &self.github.repo,
                        "--dir",
                        path,
                        "--pattern",
                        "*.zip",
                        "--pattern",
                        "*.dmg",
                        "--pattern",
                        "SHA256SUMS",
                    ],
                    true,
                )
                .await?;
            let packages = expected
                .iter()
                .copied()
                .filter(|name| name.ends_with(".zip") || name.ends_with(".dmg"))
                .collect();
            verify_checksums(&dir, &packages)
        }
        .await;
        let _ = std::fs::remove_dir_all(dir);
        result
    }
}

impl Executor for GithubExecutor {
    async fn execute(&mut self, node: Node) -> Result<Execution> {
        match node {
            Node::InspectIssue => self.inspect_issue().await,
            Node::DeliverPr => self.deliver_pr().await,
            Node::VerifyPr => {
                self.resolve_issue_pr().await?;
                self.verify_pr().await
            }
            Node::WaitMerge => {
                self.resolve_issue_pr().await?;
                self.wait_merge().await
            }
            Node::ConfirmMerge => {
                let outcome = self.wait_merge().await?;
                if matches!(outcome, Execution::Completed(_)) {
                    self.release_context(false).await?;
                }
                Ok(outcome)
            }
            Node::CheckVersion => {
                let (commit, _) = self.release_context(false).await?;
                self.check_version(&commit).await?;
                Ok(Execution::Completed(format!(
                    "version matches {} at {commit}",
                    self.tag()?
                )))
            }
            Node::PushTag => self.push_tag().await,
            Node::WaitDraft => match self.draft_after_ci().await? {
                Some(release) => Ok(Execution::Completed(release.url)),
                None => Ok(Execution::Waiting(format!(
                    "awaiting tag CI and draft for {}",
                    self.tag()?
                ))),
            },
            Node::VerifyArtifacts | Node::Publish => {
                let release = self
                    .draft_after_ci()
                    .await?
                    .context("successful tag CI and release are required")?;
                self.verify_release_artifacts(&release).await?;
                if node == Node::VerifyArtifacts {
                    return Ok(Execution::Completed(format!(
                        "package checksums verified: {}",
                        release.url
                    )));
                }
                let tag = self.tag()?;
                if release.is_draft {
                    let current = self
                        .github
                        .release(tag)
                        .await?
                        .context("release disappeared before publication")?;
                    ensure!(
                        current.assets.iter().collect::<BTreeSet<_>>()
                            == release.assets.iter().collect(),
                        "release assets changed after checksum verification"
                    );
                    ensure!(
                        self.github.tag_commit(tag).await? == self.release_commit,
                        "tag changed after checksum verification"
                    );
                    if !current.is_draft {
                        return Ok(Execution::Completed(format!(
                            "already published: {}",
                            current.url
                        )));
                    }
                    self.github
                        .raw(
                            &[
                                "release",
                                "edit",
                                tag,
                                "--repo",
                                &self.github.repo,
                                "--draft=false",
                            ],
                            false,
                        )
                        .await?;
                    let public = self
                        .github
                        .release(tag)
                        .await?
                        .context("published release not visible")?;
                    ensure!(!public.is_draft, "release is still a draft");
                    return Ok(Execution::Completed(public.url));
                }
                Ok(Execution::Completed(format!(
                    "already published: {}",
                    release.url
                )))
            }
        }
    }
}

fn safe_filename(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub fn verify_checksums(dir: &Path, expected: &BTreeSet<&str>) -> Result<()> {
    let checksum_file = dir.join("SHA256SUMS");
    let metadata = std::fs::symlink_metadata(&checksum_file)?;
    ensure!(
        metadata.file_type().is_file() && metadata.len() <= 65_536,
        "invalid checksum file"
    );
    let checksums = std::fs::read_to_string(checksum_file)?;
    let mut seen = BTreeSet::new();
    for line in checksums.lines() {
        let mut fields = line.split_whitespace();
        let digest = fields.next().context("missing checksum")?;
        let file = fields
            .next()
            .context("missing package name")?
            .trim_start_matches('*');
        ensure!(
            fields.next().is_none()
                && safe_filename(file)
                && expected.contains(file)
                && seen.insert(file),
            "unexpected or duplicate package in SHA256SUMS"
        );
        ensure!(
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "invalid SHA256"
        );
        let path = dir.join(file);
        ensure!(
            std::fs::symlink_metadata(&path)?.file_type().is_file(),
            "release asset is not a regular file"
        );
        let mut input = std::fs::File::open(path)?;
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 32_768];
        loop {
            let len = input.read(&mut buffer)?;
            if len == 0 {
                break;
            }
            hash.update(&buffer[..len]);
        }
        let actual: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        ensure!(
            actual.eq_ignore_ascii_case(digest),
            "checksum mismatch for {file}"
        );
    }
    ensure!(&seen == expected, "missing package checksum");
    Ok(())
}
