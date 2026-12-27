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

    let Json(overview) = handle_get_overview(
        Extension(ProbeCache::default()),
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
