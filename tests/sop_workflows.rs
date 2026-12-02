use nexus::sop::{Execution, Executor, Permissions, run};
use nexus::sop::{Goal, Node, Profile, RepositoryFeatures, plan};
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;

#[test]
fn matches_repository_features_without_expanding_the_requested_goal() {
    let generic = RepositoryFeatures::default();
    let macos_draft = RepositoryFeatures {
        macos_draft_release: true,
    };
    assert_eq!(
        plan(Goal::Issue, &macos_draft, None, None).unwrap().profile,
        Profile::GithubIssue
    );
    assert!(plan(Goal::Release, &generic, None, None).is_err());
    assert_eq!(
        plan(Goal::Release, &macos_draft, None, None)
            .unwrap()
            .profile,
        Profile::MacosDraftRelease
    );
}

#[test]
fn plans_an_inclusive_segment_and_rejects_invalid_endpoints() {
    let features = RepositoryFeatures {
        macos_draft_release: true,
    };
    let slice = plan(
        Goal::Release,
        &features,
        Some(Node::WaitDraft),
        Some(Node::VerifyArtifacts),
    )
    .unwrap();
    assert_eq!(slice.nodes, [Node::WaitDraft, Node::VerifyArtifacts]);
    assert!(plan(Goal::Release, &features, Some(Node::InspectIssue), None).is_err());
    assert!(
        plan(
            Goal::Release,
            &features,
            Some(Node::Publish),
            Some(Node::PushTag),
        )
        .is_err()
    );
}

#[tokio::test]
async fn never_executes_nodes_outside_the_range_or_beyond_a_wait() {
    struct RecordingExecutor(RefCell<Vec<Node>>);
    impl Executor for RecordingExecutor {
        async fn execute(&mut self, node: Node) -> anyhow::Result<Execution> {
            self.0.borrow_mut().push(node);
            Ok(if node == Node::WaitDraft {
                Execution::Waiting("CI has not finished".to_owned())
            } else {
                Execution::Completed("verified".to_owned())
            })
        }
    }
    let features = RepositoryFeatures {
        macos_draft_release: true,
    };
    let plan = plan(
        Goal::Release,
        &features,
        Some(Node::WaitDraft),
        Some(Node::Publish),
    )
    .unwrap();
    let mut executor = RecordingExecutor(RefCell::new(Vec::new()));
    let mut events = Vec::new();
    assert!(
        run(&plan, Permissions::default(), &mut executor, |_| Ok(()))
            .await
            .is_err()
    );
    assert!(executor.0.borrow().is_empty());
    run(
        &plan,
        Permissions {
            publish: true,
            ..Permissions::default()
        },
        &mut executor,
        |event| {
            events.push(event);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(*executor.0.borrow(), [Node::WaitDraft]);
    assert_eq!(events.len(), 1);
}

#[tokio::test]
async fn a_publish_slice_requires_an_existing_tag_and_verified_assets_and_reuses_a_release() {
    use nexus::sop::{Github, GithubExecutor, Input};
    let scratch = std::env::temp_dir().join(format!("nexus-sop-publish-{}", std::process::id()));
    std::fs::create_dir(&scratch).unwrap();
    let executable = scratch.join("mock-gh");
    std::fs::write(&executable, r#"#!/bin/sh
set -eu
sha=1234567812345678123456781234567812345678
printf '%s\n' "$*" >> "$0.log"
case "$*" in
  "pr view "*)
    printf '{"state":"MERGED","url":"https://github.com/acme/widget/pull/7","isDraft":false,"baseRefName":"main","mergeCommit":{"oid":"%s"},"closingIssuesReferences":[],"statusCheckRollup":[]}\n' "$sha" ;;
  *"git/ref/heads/main"*)
    printf '{"ref":"refs/heads/main","object":{"type":"commit","sha":"%s"}}\n' "$sha" ;;
  *"matching-refs/tags/v1.2.3"*)
    if [ -f "$0.tag" ]; then printf '[{"ref":"refs/tags/v1.2.3","object":{"type":"commit","sha":"%s"}}]\n' "$sha"; else printf '[]\n'; fi ;;
  *" GET repos/acme/widget")
    printf '{"default_branch":"main"}\n' ;;
  *"contents/.github/workflows/release.yml"*)
    printf "%s\n" "tags:" "github.ref_type == 'tag'" "gh release create test --draft" scripts/check-release-version.sh 'dist/*.zip' 'dist/*.dmg' dist/SHA256SUMS ;;
  *"contents/native/Info.plist"*)
    case "$*" in
      *raw+json*) printf "<key>CFBundleShortVersionString</key><string>1.2.3</string>\n" ;;
      *) printf '{}\n' ;;
    esac ;;
  *"contents/package.json"*)
    printf 'gh: Not Found (HTTP 404)\n' >&2; exit 1 ;;
  "run list "*)
    printf '[{"headSha":"%s","headBranch":"v1.2.3","status":"completed","conclusion":"success","url":"https://github.com/acme/widget/actions/runs/1"}]\n' "$sha" ;;
  "release view "*)
    draft=true
    if [ -f "$0.published" ]; then draft=false; fi
    printf '{"tagName":"v1.2.3","isDraft":%s,"url":"https://github.com/acme/widget/releases/tag/v1.2.3","assets":[{"id":"zip","name":"Widget.zip","size":3},{"id":"dmg","name":"Widget.dmg","size":3},{"id":"sums","name":"SHA256SUMS","size":153}]}\n' "$draft" ;;
  "release download "*)
    while [ "$1" != --dir ]; do shift; done
    dir=$2
    printf abc > "$dir/Widget.zip"
    printf abc > "$dir/Widget.dmg"
    if [ -f "$0.corrupt" ]; then printf abx > "$dir/Widget.zip"; fi
    hash=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
    printf '%s  Widget.zip\n%s  Widget.dmg\n' "$hash" "$hash" > "$dir/SHA256SUMS" ;;
  "release edit "*)
    touch "$0.published" ;;
  *) printf 'unexpected gh call: %s\n' "$*" >&2; exit 2 ;;
esac
"#).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let make_executor = || {
        GithubExecutor::new(
            Github::new(executable.clone(), "acme/widget".to_owned()).unwrap(),
            Input {
                issue: None,
                pr: Some(7),
                tag: Some("v1.2.3".to_owned()),
            },
            "http://127.0.0.1:3082".to_owned(),
            scratch.join("audit.jsonl"),
        )
    };
    let plan = plan(
        Goal::Release,
        &RepositoryFeatures {
            macos_draft_release: true,
        },
        Some(Node::Publish),
        Some(Node::Publish),
    )
    .unwrap();
    let permissions = Permissions {
        tag: false,
        publish: true,
    };
    let err = run(&plan, permissions, &mut make_executor(), |_| Ok(()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("missing tag"));
    std::fs::write(executable.with_extension("tag"), "").unwrap();
    std::fs::write(executable.with_extension("corrupt"), "").unwrap();
    let err = run(&plan, permissions, &mut make_executor(), |_| Ok(()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("checksum mismatch"));
    std::fs::remove_file(executable.with_extension("corrupt")).unwrap();
    for _ in 0..2 {
        run(&plan, permissions, &mut make_executor(), |_| Ok(()))
            .await
            .unwrap();
    }
    let calls = std::fs::read_to_string(executable.with_extension("log")).unwrap();
    assert_eq!(
        calls
            .lines()
            .filter(|call| call.starts_with("release edit"))
            .count(),
        1
    );
    assert!(!calls.contains("--method POST"));
    std::fs::remove_dir_all(scratch).unwrap();
}
