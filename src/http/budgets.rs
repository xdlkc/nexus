//! Management console settings and estimated worker credit usage.

use super::{Json, SharedAppState, State, StatusCode, write_failure};
use crate::core::model::ReportStatus;
use crate::infra::budgets::{BUDGET_HOLD, BudgetPolicy};
use axum::extract::rejection::JsonRejection;
use serde_json::{Map, Value, json};

type Reply = (StatusCode, Json<Value>);

fn settings(policy: Option<BudgetPolicy>) -> Reply {
    (StatusCode::OK, Json(json!({"ok": true, "policy": policy})))
}

pub(super) async fn get(State(app): State<SharedAppState>) -> Reply {
    match app.store.budget_policy() {
        Ok(policy) => settings(policy),
        Err(error) => write_failure("无法读取执行预算", error),
    }
}

pub(super) async fn update(
    State(app): State<SharedAppState>,
    request: Result<Json<Map<String, Value>>, JsonRejection>,
) -> Reply {
    let invalid = |message: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": message})),
        )
    };
    // A missing or malformed policy must never disable an active limit.
    let value = match request {
        Ok(Json(mut body)) if body.len() == 1 && body.contains_key("policy") => {
            body.remove("policy").unwrap()
        }
        Ok(_) => return invalid("请提交 policy 对象，停用时明确设为 null".into()),
        Err(error) => return invalid(error.body_text()),
    };
    let policy = match BudgetPolicy::from_setting(value) {
        Ok(policy) => policy,
        Err(error) => return invalid(error.to_string()),
    };
    match app
        .store
        .set_budget_policy(policy.as_ref(), &chrono::Utc::now().to_rfc3339())
    {
        Ok(()) => settings(policy),
        Err(error) => write_failure("无法保存执行预算", error),
    }
}

pub(super) async fn usage(State(app): State<SharedAppState>) -> Reply {
    let usage = match app.store.budget_usage(chrono::Utc::now()) {
        Ok(usage) => usage,
        Err(error) => return write_failure("无法读取预算用量", error),
    };
    // Read the current waiting reports, including tickets denied on their first
    // launch. A follow-up or a stop naturally removes a ticket from this list.
    let breakers: Vec<_> = app
        .engine
        .lock()
        .unwrap()
        .state
        .tickets
        .values()
        .filter(|ticket| ticket.is_open())
        .filter_map(|ticket| {
            let report = ticket.latest_assignment()?.latest_report.as_ref()?;
            let reason = report.summary.strip_prefix(BUDGET_HOLD)?;
            (report.status == ReportStatus::Waiting)
                .then(|| json!({"ticket_id": ticket.id, "reason": reason, "at": report.at}))
        })
        .collect();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true, "unit": "estimated_credits", "usage": usage, "breakers": breakers
        })),
    )
}
