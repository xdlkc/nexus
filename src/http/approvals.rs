//! The local SOP may request or consume. A Web operator may only decide.
use super::{AxumPath, Json, SharedAppState, State, StatusCode, write_failure};
use crate::core::engine::Engine;
use crate::sop::approval::{ApprovalCheck, ApprovalStatus, Decision, request_or_consume};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, header};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};

type Reply = (StatusCode, Json<Value>);

fn reject(status: StatusCode, message: &str) -> Reply {
    (status, Json(json!({ "ok": false, "error": message })))
}

pub(super) async fn list(State(app): State<SharedAppState>) -> Json<Value> {
    let mut approvals: Vec<_> = app
        .engine
        .lock()
        .unwrap()
        .state
        .approvals
        .values()
        .cloned()
        .collect();
    let now = Utc::now();
    for request in &mut approvals {
        request.expire(now);
    }
    approvals.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    if !approvals
        .iter()
        .any(|r| r.status == ApprovalStatus::Pending)
    {
        return Json(json!({ "approvals": approvals }));
    }
    let cfg = app.config.lock().unwrap().clone();
    let operators = read_operators(&cfg.state_dir).await.unwrap_or_default();
    let mut rows = Vec::with_capacity(approvals.len());
    for request in approvals {
        let mut row = json!(request);
        if request.status == ApprovalStatus::Pending {
            let enabled = cfg
                .release_risk_policy(&request.repo)
                .is_some_and(|policy| {
                    operators
                        .values()
                        .any(|actor| policy.authorized_reviewers.contains(actor))
                });
            row["web_enabled"] = json!(enabled);
        }
        rows.push(row);
    }
    Json(json!({ "approvals": rows }))
}

// Separate from config.json (served by the console), worker environment and
// engine snapshots. The file maps SHA-256 digests of random bearer keys to names.
async fn read_operators(state_dir: &Path) -> Option<BTreeMap<String, String>> {
    let file = tokio::fs::read(state_dir.join("approval-operators.json"))
        .await
        .ok()?;
    let operators: BTreeMap<String, String> = serde_json::from_slice(&file).ok()?;
    Some(
        operators
            .into_iter()
            .filter(|(digest, _)| {
                digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
            .map(|(digest, name)| (digest, format!("web:{name}")))
            .collect(),
    )
}

async fn operator(app: &SharedAppState, headers: &HeaderMap) -> Option<String> {
    let token = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    if !(32..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let state_dir = app.config.lock().unwrap().state_dir.clone();
    let operators = read_operators(&state_dir).await?;
    let digest: String = Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    operators.get(&digest).cloned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WebDecision {
    decision: Decision,
}

pub(super) async fn decide(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<WebDecision>,
) -> Reply {
    let Some(actor) = operator(&app, &headers).await else {
        return reject(StatusCode::UNAUTHORIZED, "需要有效的发布审批凭据");
    };
    // Workers can read config under the engine lock. Release rules are
    // file-only, so snapshot them without holding both locks.
    let cfg = app.config.lock().unwrap().clone();
    let mut live = app.engine.lock().unwrap();
    let Some(request) = live.state.approvals.get(&id) else {
        return reject(StatusCode::NOT_FOUND, "找不到此审批请求");
    };
    if !cfg
        .release_risk_policy(&request.repo)
        .is_some_and(|p| p.authorized_reviewers.contains(&actor))
    {
        return reject(StatusCode::FORBIDDEN, "没有此仓库的审批权限");
    }
    let mut staged = live.state.clone();
    let now = Utc::now();
    let request = staged.approvals.get_mut(&id).unwrap();
    if !request.decide(actor, body.decision, now) {
        return reject(StatusCode::CONFLICT, "请求已过期或已处理，请刷新");
    }
    if let Err(error) = app.store.save_engine_state(&staged, &now.to_rfc3339()) {
        return write_failure("无法保存发布审批", error);
    }
    live.state = staged;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "approval": live.state.approvals[&id] })),
    )
}

pub(super) async fn check(
    State(app): State<SharedAppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(check): Json<ApprovalCheck>,
) -> Reply {
    if !peer.ip().is_loopback() || headers.contains_key(header::ORIGIN) {
        return reject(StatusCode::FORBIDDEN, "local SOP only");
    }
    if !check.valid() {
        return reject(StatusCode::BAD_REQUEST, "invalid release target");
    }
    let cfg = app.config.lock().unwrap().clone();
    let Some(policy) = cfg.release_risk_policy(&check.repo) else {
        return reject(
            StatusCode::FORBIDDEN,
            "no release policy for this repository",
        );
    };
    let reasons = policy.risk_reasons(check.evidence.as_ref());
    if reasons.is_empty() {
        return reject(StatusCode::CONFLICT, "release policy does not match");
    }

    // Keep the lock through SQLite commit. A concurrent retry must never see
    // the same grant, and a failed save must never authorize a GitHub write.
    let mut live = app.engine.lock().unwrap();
    let mut staged = Engine::from_state(live.state.clone());
    let now = Utc::now();
    let request = match request_or_consume(&mut staged, &cfg, policy, check, reasons, now) {
        Ok(request) => request,
        Err(error) => return write_failure("could not request approval", error),
    };
    if let Err(error) = app
        .store
        .save_engine_state(&staged.state, &now.to_rfc3339())
    {
        return write_failure("could not persist approval", error);
    }
    *live = staged;
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "approval": request })),
    )
}
