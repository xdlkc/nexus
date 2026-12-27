use super::*;
use crate::router::jev::{
    ClassifierAnswer, ClassifierContext, ClassifierResult, JevClassifier, JevTriageOutcome,
};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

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

    let Json(overview) = handle_get_overview(
        State(test_app(dir.clone())),
        Query(OverviewQuery {
            toolchain: Some(false),
        }),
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

async fn config_request(
    router: &Router,
    payload: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder().uri("/api/config");
    let body = if let Some(payload) = payload {
        request = request
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json");
        Body::from(payload.to_string())
    } else {
        Body::empty()
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
async fn config_api_rejects_invalid_fields_without_saving_any_changes() {
    let dir = std::env::temp_dir().join(format!("nexus-config-validation-{}", std::process::id()));
    let app = test_app(dir.clone());
    let config_path = app.config.lock().unwrap().save().unwrap();
    let disk_before = std::fs::read(&config_path).unwrap();
    let router = build_http_router(app.clone());
    let (status, original) = config_request(&router, None).await;
    assert_eq!(status, StatusCode::OK);

    for (field, mut payload) in [
        (
            "default_repo",
            json!({"default_repo": "https://example.invalid/owner/demo"}),
        ),
        ("default_repo", json!({"default_repo": "unknown-alias"})),
        (
            "github_repos",
            json!({"github_repos": ["acme/valid", "https://github.com/acme/demo/issues/47"]}),
        ),
        (
            "github_repos",
            json!({"github_repos": ["https://github.com@other.invalid/acme/demo"]}),
        ),
        (
            "agent_identity.git_user_email",
            json!({"agent_identity": {"git_user_name": "QA", "git_user_email": "qa-not-an-email"}, "default_repo": "acme/demo"}),
        ),
        (
            "agent_identity.git_user_email",
            json!({"agent_identity": {"git_user_name": "QA", "git_user_email": " "}}),
        ),
    ] {
        payload["bot_name"] = json!("Unrelated change");
        let (status, error) = config_request(&router, Some(payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["ok"], false);
        assert_eq!(error["field"], field);
        assert_eq!(config_request(&router, None).await.1, original);
        assert_eq!(std::fs::read(&config_path).unwrap(), disk_before);
    }

    app.config
        .lock()
        .unwrap()
        .repositories
        .insert("local-demo".into(), dir.join("checkout"));
    let (status, saved) = config_request(&router, Some(json!({
        "github_repos": [" HTTP://GITHUB.COM/Example/Source.git/ ", "other/repo"],
        "default_repo": "https://github.com/Example/Source?tab=readme#usage",
        "agent_identity": { "git_user_name": "QA", "git_user_email": " 123+qa@users.noreply.github.com " },
    }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["config"]["default_repo"], "Example/Source");
    assert_eq!(
        saved["config"]["github"]["repos"],
        json!(["Example/Source", "other/repo"])
    );
    assert_eq!(
        saved["config"]["agent_identity"]["git_user_email"],
        "123+qa@users.noreply.github.com"
    );

    let (status, saved) =
        config_request(&router, Some(json!({"default_repo": " local-demo "}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["config"]["default_repo"], "local-demo");
    let persisted = NexusConfig::load_or_default(&dir).unwrap();
    assert_eq!(persisted.default_repo.as_deref(), Some("local-demo"));
    assert_eq!(persisted.github.repos, ["Example/Source", "other/repo"]);

    let (status, saved) = config_request(
        &router,
        Some(json!({"default_repo": "", "github_repos": []})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["config"]["default_repo"], serde_json::Value::Null);
    assert_eq!(saved["config"]["github"]["repos"], json!([]));
    std::fs::remove_dir_all(dir).unwrap();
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
