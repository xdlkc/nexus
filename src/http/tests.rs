use super::*;
use crate::router::jev::{
    ClassifierAnswer, ClassifierContext, ClassifierResult, JevClassifier, JevTriageOutcome,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

fn test_app(dir: PathBuf) -> SharedAppState {
    SharedAppState {
        engine: Arc::new(Mutex::new(Engine::new("test"))),
        config: Arc::new(Mutex::new(NexusConfig::default_with_state_dir(dir))),
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
    }
}

#[tokio::test]
async fn polling_does_not_rewrite_memory_or_run_probes() {
    let dir = std::env::temp_dir().join(format!("nexus-polling-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let memory = dir.join("MEMORY.md");
    std::fs::write(&memory, "my notes").unwrap();

    let overview = overview_snapshot(
        &ProbeCache::default(),
        &test_app(dir.clone()),
        OverviewQuery {
            toolchain: Some(false),
        },
    )
    .await;
    assert_eq!(overview.memory, "my notes");
    assert_eq!(std::fs::read_to_string(&memory).unwrap(), "my notes");
    assert!(overview.toolchain.is_empty());
    std::fs::remove_file(memory).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[tokio::test]
async fn failed_saves_do_not_change_the_live_configuration() {
    // A regular file makes the state directory unavailable even under root.
    let dir = std::env::temp_dir().join(format!("nexus-no-directory-{}", std::process::id()));
    std::fs::File::create_new(&dir).unwrap();
    let app = test_app(dir.clone());
    let original = app.config.lock().unwrap().default_repo.clone();
    let payload = serde_json::from_value(json!({"default_repo": "sample/new"})).unwrap();
    let (status, Json(result)) = handle_update_config(State(app.clone()), Json(payload)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(result["ok"], false);
    assert_eq!(app.config.lock().unwrap().default_repo, original);

    let (status, _) = handle_set_accept_mode(
        State(app.clone()),
        Json(AcceptModePayload {
            accept_mode: AcceptMode::Off,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(app.config.lock().unwrap().accept_mode, AcceptMode::Auto);
    assert_eq!(
        app.engine.lock().unwrap().state.accept_mode,
        Some(AcceptMode::Observe)
    );
    std::fs::remove_file(dir).unwrap();
}

#[tokio::test]
async fn diagnostic_uses_the_same_single_classification_for_preview_and_route() {
    struct Counter(AtomicUsize);
    impl JevClassifier for Counter {
        async fn classify(&self, _: &ClassifierContext) -> anyhow::Result<ClassifierResult> {
            let call = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ClassifierResult {
                model: "demo".into(),
                answers: BTreeMap::from([(
                    "injection_risk".into(),
                    ClassifierAnswer::Bool {
                        probability: if call == 0 { 0.91 } else { 0.0 },
                    },
                )]),
            })
        }
    }
    let classifier = Counter(AtomicUsize::new(0));
    let input = JevTriageInput {
        triggers: &[],
        strength: AdmissionStrength::Explicit,
        accept_mode: AcceptMode::Auto,
        thread_messages: &[],
        open_tickets: &[],
        rules: &[],
    };
    let (result, outcome) = preview_jev_triage(&classifier, &input).await.unwrap();
    assert_eq!(classifier.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        result.answers["injection_risk"],
        ClassifierAnswer::Bool { probability: 0.91 }
    );
    assert_eq!(
        outcome,
        JevTriageOutcome::DropInjection {
            injection_probability: 0.91
        }
    );
}

async fn save_settings(
    app: &SharedAppState,
    body: serde_json::Value,
    expected: StatusCode,
) -> serde_json::Value {
    let (code, Json(reply)) = handle_update_config(
        State(app.clone()),
        Json(serde_json::from_value(body).unwrap()),
    )
    .await;
    assert_eq!(code, expected, "{reply}");
    reply
}

#[tokio::test]
async fn settings_merge_independent_tabs_and_reject_stale_same_field_writes() {
    let dir = std::env::temp_dir().join(format!("nexus-tabs-{}", std::process::id()));
    let app = test_app(dir.clone());
    let original = app.config.lock().unwrap().clone();
    let first = json!({"edits":{
        "default_repo":{"before":original.default_repo,"after":"sample/blue"},
        "agent_identity.git_user_email":{"before":original.agent_identity.git_user_email,"after":"blue@example.org"}
    }});
    save_settings(&app, first, StatusCode::OK).await;
    let second = json!({"edits":{"agent_identity.git_user_name":{"before":original.agent_identity.git_user_name,"after":"QA Check"}}});
    let saved = save_settings(&app, second, StatusCode::OK).await;
    assert_eq!(saved["config"]["default_repo"], "sample/blue");
    assert_eq!(
        saved["config"]["agent_identity"]["git_user_email"],
        "blue@example.org"
    );
    assert_eq!(
        saved["config"]["agent_identity"]["git_user_name"],
        "QA Check"
    );
    let mut stale = json!({"edits":{
        "default_repo":{"before":original.default_repo,"after":"sample/red"},
        "agent_identity.git_user_name":{"before":"QA Check","after":"Another"}
    }});
    let response = save_settings(&app, stale.clone(), StatusCode::CONFLICT).await;
    assert_eq!(response["conflicts"], json!({"default_repo":"sample/blue"}));
    let disk = NexusConfig::load_or_default(&dir).unwrap();
    assert_eq!(disk.agent_identity.git_user_name, "QA Check");
    assert_eq!(disk.default_repo.as_deref(), Some("sample/blue"));
    stale["edits"]["default_repo"]["before"] = json!("sample/blue");
    let reply = save_settings(&app, stale, StatusCode::OK).await;
    assert_eq!(reply["config"]["default_repo"], "sample/red");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn settings_validate_atomically_normalize_github_urls_and_keep_aliases() {
    let dir = std::env::temp_dir().join(format!("nexus-validation-{}", std::process::id()));
    let app = test_app(dir.clone());
    app.config
        .lock()
        .unwrap()
        .repositories
        .insert("my_alias".into(), dir.join("checkout"));
    let saved=save_settings(&app,json!({
        "default_repo":" https://github.com/Acme/tool.git/ ",
        "github_repos":["https://github.com/Acme/tool?tab=readme","Acme/tool","my_alias"],
        "agent_identity":{"git_user_name":"Agent","git_user_email":" 123+bot@users.noreply.github.com "},
    }),StatusCode::OK).await;
    assert_eq!(saved["config"]["default_repo"], "Acme/tool");
    assert_eq!(
        saved["config"]["github"]["repos"],
        json!(["Acme/tool", "my_alias"])
    );
    assert_eq!(
        saved["config"]["agent_identity"]["git_user_email"],
        "123+bot@users.noreply.github.com"
    );
    let file = dir.join("config.json");
    let disk = std::fs::read(&file).unwrap();
    for repo in [
        "https://example.invalid/owner/demo",
        "https://github.com/acme/demo/issues",
        "../repo",
        "x//y",
        "owner/",
        "https://github.com/only",
        "a b",
        "git@github.com:a/b",
        "https://github.com.evil/a/b",
    ] {
        for (key, value) in [
            ("default_repo", json!(repo)),
            ("github_repos", json!(["x/y", repo])),
        ] {
            let result = save_settings(
                &app,
                json!({(key):value,"bot_name":"incorrect"}),
                StatusCode::BAD_REQUEST,
            )
            .await;
            assert_eq!(result["field"], key);
        }
    }
    for email in [
        "",
        "qa-not-an-email",
        "a@",
        "a b@example.org",
        "a@b@c",
        "a@-test.org",
        "a..b@dev.org",
        "a@test..com",
        "a@b\n[core]",
    ] {
        let result=save_settings(&app,json!({
            "default_repo":"changed/repo","agent_identity":{"git_user_name":"Changed","git_user_email":email}
        }),StatusCode::BAD_REQUEST).await;
        assert_eq!(result["field"], "agent_identity.git_user_email");
    }
    for payload in [
        json!({"default_repo":"unknown_alias","bot_name":"incorrect"}),
        json!({"edits":{
            "default_repo":{"before":"Acme/tool","after":"unknown_alias"}
        }}),
    ] {
        let result = save_settings(&app, payload, StatusCode::BAD_REQUEST).await;
        assert_eq!(result["field"], "default_repo");
    }
    save_settings(
        &app,
        json!({"edits":{"agent_identity.git_user_email":{
            "before":"123+bot@users.noreply.github.com","after":"invalid"
        }}}),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(std::fs::read(&file).unwrap(), disk);
    assert_eq!(
        handle_get_config(State(app.clone())).await.0,
        saved["config"]
    );
    let alias = save_settings(
        &app,
        json!({"edits":{"default_repo":{"before":"Acme/tool","after":" my_alias "}}}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(alias["config"]["default_repo"], "my_alias");
    assert_eq!(
        NexusConfig::load_or_default(&dir)
            .unwrap()
            .default_repo
            .as_deref(),
        Some("my_alias")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
