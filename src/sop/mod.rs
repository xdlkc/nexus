use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::future::Future;

pub mod approval;
mod github;
pub(crate) use github::valid_repo_component;
pub use github::{Github, GithubExecutor, Input, evidence, verify_checksums};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Goal {
    Issue,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Node {
    InspectIssue,
    DeliverPr,
    VerifyPr,
    WaitMerge,
    ConfirmMerge,
    CheckVersion,
    PushTag,
    WaitDraft,
    VerifyArtifacts,
    Publish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    GithubIssue,
    MacosDraftRelease,
}

const ISSUE_NODES: &[Node] = &[
    Node::InspectIssue,
    Node::DeliverPr,
    Node::VerifyPr,
    Node::WaitMerge,
];
const RELEASE_NODES: &[Node] = &[
    Node::ConfirmMerge,
    Node::CheckVersion,
    Node::PushTag,
    Node::WaitDraft,
    Node::VerifyArtifacts,
    Node::Publish,
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RepositoryFeatures {
    pub macos_draft_release: bool,
}

impl RepositoryFeatures {
    pub fn from_release_workflow(source: &str) -> Self {
        Self {
            macos_draft_release: [
                "tags:",
                "github.ref_type == 'tag'",
                "gh release create ",
                "--draft",
                "scripts/check-release-version.sh",
                "dist/*.zip",
                "dist/*.dmg",
                "dist/SHA256SUMS",
            ]
            .iter()
            .all(|feature| source.contains(feature)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub profile: Profile,
    pub nodes: Vec<Node>,
}

pub fn plan(
    goal: Goal,
    features: &RepositoryFeatures,
    from: Option<Node>,
    to: Option<Node>,
) -> Result<Plan> {
    let (profile, nodes) = match goal {
        Goal::Issue => (Profile::GithubIssue, ISSUE_NODES),
        Goal::Release if features.macos_draft_release => {
            (Profile::MacosDraftRelease, RELEASE_NODES)
        }
        Goal::Release => {
            bail!("no supported draft release workflow on the repository default branch")
        }
    };
    let position = |node| {
        nodes
            .iter()
            .position(|candidate| *candidate == node)
            .with_context(|| format!("{node:?} is not a node of {profile:?}"))
    };
    let start = from.map(position).transpose()?.unwrap_or(0);
    let end = to.map(position).transpose()?.unwrap_or(nodes.len() - 1);
    if start > end {
        bail!("the start node must precede or equal the end node");
    }
    Ok(Plan {
        profile,
        nodes: nodes[start..=end].to_vec(),
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Permissions {
    pub tag: bool,
    pub publish: bool,
}

impl Permissions {
    pub fn check(self, plan: &Plan) -> Result<()> {
        if plan.nodes.contains(&Node::PushTag) && !self.tag {
            bail!("push-tag requires --allow-tag");
        }
        if plan.nodes.contains(&Node::Publish) && !self.publish {
            bail!("publish requires --allow-publish");
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", content = "detail", rename_all = "kebab-case")]
pub enum Execution {
    Completed(String),
    Waiting(String),
    Blocked(String),
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub node: Node,
    #[serde(flatten)]
    pub outcome: Execution,
}

pub trait Executor {
    fn execute(&mut self, node: Node) -> impl Future<Output = Result<Execution>>;
}

pub async fn run(
    plan: &Plan,
    permissions: Permissions,
    executor: &mut impl Executor,
    mut record: impl FnMut(Event) -> Result<()>,
) -> Result<()> {
    permissions.check(plan)?;
    for node in plan.nodes.iter().copied() {
        match executor.execute(node).await {
            Ok(outcome) => {
                let completed = matches!(outcome, Execution::Completed(_));
                record(Event { node, outcome })?;
                if !completed {
                    break;
                }
            }
            Err(error) => {
                record(Event {
                    node,
                    outcome: Execution::Blocked(format!("{error:#}")),
                })?;
                return Err(error);
            }
        }
    }
    Ok(())
}
