//! Local feedback tracking. Only a confirmed Return can queue work.
use super::{AxumPath, Engine, EngineState, Json, SharedAppState, State, StatusCode, header};
use crate::core::briefing::{BriefKind, ReplyKind};
use crate::core::feedback::{Action, Delivery, Feedback, Report};
use crate::infra::retest::merged;
use axum::{extract::rejection::JsonRejection, response::IntoResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Error = (StatusCode, Json<Value>);
type Body<T> = Result<Json<T>, JsonRejection>;

fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"ok":false, "error":message})))
}

fn invalid(message: &str) -> Error {
    error(StatusCode::BAD_REQUEST, message)
}

fn conflict() -> Error {
    error(
        StatusCode::CONFLICT,
        "反馈或工单已变化，请保留修改，重新载入后核对",
    )
}

fn unavailable(_: anyhow::Error) -> Error {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "无法读写反馈，请稍后再试",
    )
}

fn response(body: Value) -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], Json(body))
}

// Use only the engine's own follows. Do not infer a merge from report text,
// the last PR to close, a foreign follow, or a PR claimed by two tickets.
fn delivery(state: &EngineState, report: &Report) -> Option<Delivery> {
    use BriefKind::*;
    let id = report.ticket_id.as_ref()?;
    let ticket = state.tickets.get(id);
    let item = ticket.and_then(|t| t.brief_item());
    let kind = item.as_ref().map(|i| &i.kind);
    let mut prs = vec![];
    let owned = ticket.map_or(0, |t| {
        t.follows
            .iter()
            .filter(|f| f.own && f.thread_key.starts_with("github:pr:"))
            .count()
    });
    if kind == Some(&Merged) {
        prs = merged(state)
            .into_iter()
            .filter(|pr| &pr.ticket.id == id)
            .map(|pr| format!("{}/pull/{}", pr.repo, pr.number))
            .collect();
    }
    let (label, can_verify) = match kind {
        Some(Merged) if owned > 0 && owned == prs.len() => ("PR 已合并", true),
        Some(Completed) if owned == 0 => ("工单已交付", true),
        Some(Merged | Completed) => ("合并情况待核实", false),
        Some(Closed) => ("PR 关闭未合并", false),
        Some(Review) => ("等待验收", false),
        Some(Question) => ("等你回答", false),
        Some(DeliveryError | Blocked) => ("工单受阻", false),
        None if ticket.is_some_and(|t| t.is_open()) => ("工单处理中", false),
        None => ("工单不可用", false),
    };
    Some(Delivery {
        label: label.into(),
        prs,
        can_verify,
        can_return: item.as_ref().is_some_and(|i| i.can_follow_up)
            && ticket.is_some_and(|t| t.mandate.policy_version == state.policy_version),
        revision: item.map(|i| i.revision),
    })
}

fn view(item: Feedback, delivery: Option<Delivery>) -> Value {
    json!({"item":item, "stage":item.stage(), "delivery":delivery})
}

fn detail(item: Feedback, state: &EngineState) -> impl IntoResponse + use<> {
    let info = delivery(state, &item.report);
    response(json!({"ok":true, "detail":view(item, info)}))
}

fn check_link(report: &Report, state: &EngineState) -> Result<(), Error> {
    let ticket = report
        .ticket_id
        .as_ref()
        .and_then(|id| state.tickets.get(id));
    if report.ticket_id.is_some() && ticket.is_none() {
        return Err(invalid("找不到要关联的工单"));
    }
    if let Some(id) = &report.origin_id {
        let source = ticket.filter(|t| &t.origin_trigger_id == id).and_then(|t| {
            state
                .triggers
                .get(id)
                .filter(|tr| tr.thread_key == t.origin_thread_key)
        });
        if !source.is_some_and(|tr| !tr.actor_is_bot && tr.text.trim() == report.quote.trim()) {
            return Err(invalid("原话与关联工单的来源不符"));
        }
    }
    Ok(())
}

fn load(app: &SharedAppState, id: &str) -> Result<(Feedback, String), Error> {
    app.store
        .feedback(id)
        .map_err(unavailable)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "找不到这条反馈"))
}

pub(super) async fn list(State(app): State<SharedAppState>) -> Result<impl IntoResponse, Error> {
    let items = app.store.feedback_list().map_err(unavailable)?;
    Ok(response(json!({"ok":true, "items":items})))
}

pub(super) async fn read(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, Error> {
    let item = load(&app, &id)?.0;
    Ok(detail(item, &app.engine.lock().unwrap().state))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    id: String,
    report: Report,
}

fn fingerprint(request: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(request).expect("serializable feedback request");
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) async fn create(
    State(app): State<SharedAppState>,
    payload: Body<Create>,
) -> Result<impl IntoResponse, Error> {
    let Json(request) = payload.map_err(|_| invalid("请核对反馈内容"))?;
    if request.id.len() != 32 || !request.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("反馈编号无效"));
    }
    let hash = fingerprint(&request);
    let engine = app.engine.lock().unwrap();
    check_link(&request.report, &engine.state)?;
    let mut item = Feedback::new(request.id, request.report, &chrono::Utc::now().to_rfc3339())
        .map_err(invalid)?;
    if !app
        .store
        .save_feedback(&item, &hash, None)
        .map_err(unavailable)?
    {
        let (existing, prior) = load(&app, &item.id)?;
        if hash != prior {
            return Err(conflict());
        }
        item = existing;
    }
    Ok(detail(item, &engine.state))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    revision: u32,
    action: Action,
}

pub(super) async fn change(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    payload: Body<Change>,
) -> Result<impl IntoResponse, Error> {
    let Json(change) = payload.map_err(|_| invalid("请核对回访内容和版本"))?;
    let hash = fingerprint(&change);
    let mut live = app.engine.lock().unwrap();
    let (mut item, prior) = load(&app, &id)?;
    if hash == prior {
        return Ok(detail(item, &live.state));
    }
    if item.revision != change.revision {
        return Err(conflict());
    }
    let now = chrono::Utc::now().to_rfc3339();
    let info = delivery(&live.state, &item.report);
    let mut staged = None;
    match &change.action {
        Action::Edit { report } => check_link(report, &live.state)?,
        Action::Return { brief, body } => {
            let ticket = item
                .report
                .ticket_id
                .as_ref()
                .ok_or_else(|| invalid("未关联工单"))?;
            let mut engine = Engine::from_state(live.state.clone());
            // Reuse the one-ticket policy, subscription, revision and idle checks.
            engine
                .reply_to_brief(ticket, brief, ReplyKind::FollowUp, body, &now)
                .map_err(|_| conflict())?;
            staged = Some(engine);
        }
        Action::Verify { brief, .. }
            if info.as_ref().and_then(|d| d.revision.as_ref()) != brief.as_ref() =>
        {
            return Err(conflict());
        }
        _ => {}
    }
    item.apply(change.action, info.as_ref(), &now)
        .map_err(invalid)?;
    if !app
        .store
        .save_feedback(&item, &hash, staged.as_ref().map(|e| &e.state))
        .map_err(unavailable)?
    {
        return Err(conflict());
    }
    if let Some(engine) = staged {
        *live = engine;
    }
    Ok(detail(item, &live.state))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Practice {
    id: String,
    actions: Vec<Action>,
}

// Replay against two built-in examples. No store, ticket lookup or execution path.
pub(super) async fn rehearse(payload: Body<Vec<Practice>>) -> Result<impl IntoResponse, Error> {
    let Json(practice) = payload.map_err(|_| invalid("演练内容有误"))?;
    if practice.len() != 2
        || practice[0].id != "retry"
        || practice[1].id != "double"
        || practice.iter().any(|p| p.actions.len() > 100)
    {
        return Err(invalid("请重新开始演练"));
    }
    let mut examples = vec![];
    for p in practice {
        let first = p.id == "retry";
        let (origin, quote, steps, evidence) = if first {
            (
                "飞书 · 运营群",
                "导出超时后点了重试，下载列表里多了一份一样的文件。",
                "导出一份报表，超时后点「重试」，看看下载列表里是否只有一份文件。",
                "已在测试环境断网重试两次，下载列表里只有一份报表。",
            )
        } else {
            (
                "钉钉 · 试用群",
                "手机上连点两下导出，会收到两份报表。",
                "请在手机上连续点两次「导出」，看看收到几份报表。",
                "已在手机上连续点两次，只收到一份报表。",
            )
        };
        let mut item = Feedback::new(
            p.id,
            Report {
                origin: origin.into(),
                quote: quote.into(),
                ticket_id: Some("示例工单".into()),
                origin_id: None,
            },
            "2026-12-27T01:20:00Z",
        )
        .map_err(invalid)?;
        let info = Delivery {
            label: "PR 已合并".into(),
            revision: Some("demo".into()),
            can_return: true,
            can_verify: true,
            prs: vec!["sample/export/pull/41".into()],
        };
        let sample = json!({"version":"v2.8.1", "evidence":evidence, "steps":steps});
        if !first {
            item.apply(
                Action::Verify {
                    version: "v2.8.1".into(),
                    evidence: evidence.into(),
                    steps: steps.into(),
                    brief: info.revision.clone(),
                },
                Some(&info),
                "2026-12-27T06:10:00Z",
            )
            .map_err(invalid)?;
            item.apply(
                Action::Contact {
                    body: format!("已在 v2.8.1 复测。{steps}"),
                },
                Some(&info),
                "2026-12-27T06:15:00Z",
            )
            .map_err(invalid)?;
        }
        for (index, action) in p.actions.into_iter().enumerate() {
            if matches!(action, Action::Edit { .. }) {
                return Err(invalid("演练不能关联实际工单"));
            }
            let at = chrono::DateTime::parse_from_rfc3339("2026-12-27T07:00:00Z").unwrap()
                + chrono::Duration::minutes(index as i64);
            item.apply(action, Some(&info), &at.to_rfc3339())
                .map_err(invalid)?;
        }
        let mut detail = view(item, Some(info));
        detail["sample"] = sample;
        examples.push(detail);
    }
    Ok(response(json!({"ok":true, "examples":examples})))
}
