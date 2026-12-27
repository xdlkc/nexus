use super::*;
use crate::config::NexusConfig;
use crate::core::engine::Engine;
use crate::core::model::{AdmissionStrength, ReportStatus, TaskKind};
use crate::infra::store::SqliteStore;
use crate::router::llm::{LlmCompletionResponse, LlmToolCall};
use std::sync::{Arc, Mutex};

const QUOTE: &str = "旧格式仍有用户。";

fn setup() -> (SharedAppState, String, Ask) {
    let mut engine = Engine::new("private-directory");
    engine.receive_trigger(
        serde_json::from_value(json!({
            "id":"origin","source_id":"feishu","source_kind":"feishu","external_id":"1",
            "thread_key":"topic","actor_id":"private-name","actor_is_bot":false,
            "addressed_agent":true,"text":"private-request","at":"now"
        }))
        .unwrap(),
        AdmissionStrength::Explicit,
    );
    let id = engine
        .accept_ticket(
            "origin",
            "private-title",
            None,
            AdmissionStrength::Explicit,
            vec![],
            TaskKind::QuickCode.default_target(),
            None,
            "now",
        )
        .unwrap();
    engine
        .record_worker_report(
            &id,
            ReportStatus::Waiting,
            format!("{}{}{}", "甲".repeat(2400), QUOTE, "乙".repeat(2400)),
            Some("是否保留？".into()),
            None,
            None,
            "now",
        )
        .unwrap();
    let config = NexusConfig::default_with_state_dir("private-config".into());
    let input = Ask {
        revision: engine.state.tickets[&id].brief_item().unwrap().revision,
        source: Source::Summary,
        quote: QUOTE.into(),
        question: "有多少？".into(),
        previous: Some(Previous {
            question: "为什么？".into(),
            answer: "尚未停用。".into(),
        }),
        provider: config.router_llm.provider.clone(),
        model: config.router_llm.model.clone(),
    };
    let app = SharedAppState {
        engine: Arc::new(Mutex::new(engine)),
        config: Arc::new(Mutex::new(config)),
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
    };
    (app, id, input)
}

fn reply() -> Value {
    json!({"answer":"仍有人使用。", "evidence": QUOTE, "unknown":"未提供人数。", "draft":"请先核实还有多少人在用。"})
}

struct Client<F>(F);

impl<F: Fn(&LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> + Send + Sync> LlmClient
    for Client<F>
{
    async fn complete(&self, req: &LlmCompletionRequest) -> anyhow::Result<LlmCompletionResponse> {
        (self.0)(req)
    }
}

#[tokio::test]
async fn private_turn_keeps_late_unicode_selection_without_history_or_writes() {
    let (app, id, input) = setup();
    let before = app.engine.lock().unwrap().state.clone();
    let client = Client(|request: &LlmCompletionRequest| {
        assert!(app.engine.try_lock().is_ok() && app.config.try_lock().is_ok());
        assert!(request.tools.is_empty());
        assert_eq!(request.messages.len(), 2);
        let body = &request.messages[1].content;
        assert!(!body.contains("private-"));
        let packet: Value = serde_json::from_str(body).unwrap();
        let report = packet["report"]["summary"].as_str().unwrap();
        assert!(report.contains(QUOTE));
        assert_eq!(report.chars().count(), 1600);
        assert_eq!(packet["report"]["question"], "是否保留？");
        assert_eq!(packet["previous"]["question"], "为什么？");
        assert_eq!(packet["question"], "有多少？");
        Ok(LlmCompletionResponse {
            content: reply().to_string(),
            tool_calls: vec![],
        })
    });
    let Json(receipt) = answer(&app, &id, input, &client).await.unwrap();
    assert_eq!(receipt["ticket_id"], id);
    assert_eq!(receipt["evidence_source"], "summary");
    assert_eq!(receipt["reply"], reply());
    assert_eq!(app.engine.lock().unwrap().state, before);
    assert!(app.store.load_engine_state().unwrap().is_none());
}

#[tokio::test]
async fn stale_model_result_is_rejected_even_with_polling_off() {
    let (app, id, input) = setup();
    let client = Client(|_: &LlmCompletionRequest| {
        let mut engine = app.engine.try_lock().unwrap();
        engine
            .record_worker_report(
                &id,
                ReportStatus::Waiting,
                QUOTE,
                Some("已换问题".into()),
                None,
                None,
                "now",
            )
            .unwrap();
        Ok(LlmCompletionResponse {
            content: reply().to_string(),
            tool_calls: vec![],
        })
    });
    assert_eq!(
        answer(&app, &id, input, &client).await.unwrap_err().0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn tool_calls_untrusted_citations_and_provider_errors_never_escape() {
    for case in [
        "tool",
        "citation",
        "provider",
        "unknown_field",
        "blank",
        "oversized",
        "history",
    ] {
        let (app, id, input) = setup();
        let before = app.engine.lock().unwrap().state.clone();
        let client = Client(|_: &LlmCompletionRequest| {
            let mut content = reply();
            let mut tool_calls = vec![];
            match case {
                "provider" => anyhow::bail!("private-error"),
                "tool" => tool_calls.push(LlmToolCall {
                    id: "x".into(),
                    name: "orchestrator_route".into(),
                    arguments: json!({}),
                }),
                "citation" => content["evidence"] = json!("没有用户"),
                "history" => content["evidence"] = json!("尚未停用。"),
                "unknown_field" => content["extra"] = json!("private-extra"),
                "blank" => content["answer"] = json!("  "),
                "oversized" => content["draft"] = json!("长".repeat(401)),
                _ => unreachable!(),
            }
            Ok(LlmCompletionResponse {
                content: content.to_string(),
                tool_calls,
            })
        });
        let (status, Json(error)) = answer(&app, &id, input, &client).await.unwrap_err();
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(!error.to_string().contains("private-"));
        assert_eq!(app.engine.lock().unwrap().state, before);
        assert!(app.store.load_engine_state().unwrap().is_none());
    }
}

#[tokio::test]
async fn changing_providers_drops_the_in_flight_turn() {
    let (app, id, input) = setup();
    let client = Client(|_: &LlmCompletionRequest| {
        app.config.lock().unwrap().router_llm.provider = "another".into();
        Ok(LlmCompletionResponse {
            content: reply().to_string(),
            tool_calls: vec![],
        })
    });
    assert_eq!(
        answer(&app, &id, input, &client).await.unwrap_err().0,
        StatusCode::CONFLICT
    );
}
