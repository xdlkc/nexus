//! Only explicit refreshes contact GitHub. Both endpoints derive the PR from
//! the live engine, never from a report URL or the overview's inferred follows.

use super::{
    ApiError, AxumPath, Engine, Json, ReviewTarget, SharedAppState, State, StatusCode, conflict,
    error, header, target, ticket,
};
use crate::core::model::ReviewRecord;
use crate::sop::{
    Github,
    evidence::{EvidenceBundle, EvidenceError},
};
use axum::response::IntoResponse;
use serde_json::json;
use std::time::Duration;

#[derive(PartialEq, Eq)]
struct EvidenceTarget {
    review: ReviewTarget,
    github: Github,
    issue: u64,
    pr: u64,
}

impl EvidenceTarget {
    fn resolve(app: &SharedAppState, engine: &Engine, id: &str) -> Result<Self, ApiError> {
        let ticket = ticket(engine, id)?;
        let (repo, issue) = ticket
            .github_issue()
            .filter(|(_, number)| *number > 0 && ticket.id == id)
            .ok_or_else(|| conflict("Evidence requires a GitHub issue ticket"))?;
        let mut owned = ticket
            .follows
            .iter()
            .filter(|follow| follow.own)
            .filter_map(|follow| follow.thread_key.strip_prefix("github:pr:"));
        let (Some(key), None) = (owned.next(), owned.next()) else {
            return Err(conflict("Expected exactly one owned PR for this issue"));
        };
        let pr = key
            .split_once('#')
            .filter(|(owner_repo, _)| owner_repo.eq_ignore_ascii_case(repo))
            .and_then(|(_, number)| number.parse::<u64>().ok())
            .filter(|number| *number > 0)
            .ok_or_else(|| conflict("Expected a valid PR in the issue repository"))?;
        let review = target(app, ticket)?;
        let executable = app.config.lock().unwrap().github.gh_bin.clone();
        let github = Github::new(executable, repo.to_owned())
            .map_err(|_| conflict("Invalid GitHub repository"))?;
        Ok(Self {
            review,
            github,
            issue,
            pr,
        })
    }

    async fn local_head(&self) -> Result<String, ApiError> {
        tokio::time::timeout(Duration::from_secs(15), self.review.head_oid())
            .await
            .map_err(|_| conflict("Git review timed out"))?
            .map_err(conflict)
    }

    fn revalidate(&self, app: &SharedAppState, engine: &Engine, id: &str) -> Result<(), ApiError> {
        if Self::resolve(app, engine, id)? != *self {
            return Err(conflict(
                "The assignment or linked PR changed during review",
            ));
        }
        Ok(())
    }
}

fn response(
    assignment_id: &str,
    bundle: Option<EvidenceBundle>,
    head: Option<String>,
    reviews: &[ReviewRecord],
) -> impl IntoResponse + use<> {
    let stale = bundle
        .as_ref()
        .is_some_and(|b| Some(&b.head_oid) != head.as_ref());
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "assignment_id": assignment_id, "reviews": reviews,
            "bundle": bundle, "local_head_oid": head, "stale": stale,
        })),
    )
}

pub async fn read(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let current = EvidenceTarget::resolve(&app, &app.engine.lock().unwrap(), &id)?;
    let key = format!("evidence/{id}/{}", current.review.assignment_id);
    let unreadable = || {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not read PR evidence",
        )
    };
    let bundle: Option<EvidenceBundle> = app
        .store
        .get_setting(&key)
        .map_err(|_| unreadable())?
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| unreadable())?;
    if let Some(bundle) = &bundle
        && (bundle.ticket_id != id
            || bundle.assignment_id != current.review.assignment_id
            || bundle.issue_number != current.issue
            || bundle.pr_url != current.github.pr_url(current.pr))
    {
        return Err(conflict(
            "Saved evidence belongs to a different assignment or PR",
        ));
    }
    // A new rework assignment has no evidence yet. Keep past verdicts visible
    // with their original assignment and commit, even before checkout.
    let head = if bundle.is_some() {
        Some(current.local_head().await?)
    } else {
        None
    };
    let engine = app.engine.lock().unwrap();
    current.revalidate(&app, &engine, &id)?;
    Ok(response(
        &current.review.assignment_id,
        bundle,
        head,
        &ticket(&engine, &id)?.reviews,
    ))
}

pub async fn refresh(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, ApiError> {
    let current = EvidenceTarget::resolve(&app, &app.engine.lock().unwrap(), &id)?;
    let key = format!("evidence/{id}/{}", current.review.assignment_id);
    let storage_error = || {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not save PR evidence",
        )
    };
    let previous = app.store.get_setting(&key).map_err(|_| storage_error())?;
    let bundle = current
        .github
        .collect_evidence(
            &id,
            &current.review.assignment_id,
            current.issue,
            current.pr,
            &current.review.branch,
        )
        .await
        .map_err(|err| match err {
            EvidenceError::Lookup => error(
                StatusCode::BAD_GATEWAY,
                "Could not retrieve valid PR evidence from GitHub",
            ),
            EvidenceError::Conflict(reason) => conflict(reason),
        })?;
    let head = current.local_head().await?;
    let value = serde_json::to_value(&bundle).map_err(|_| storage_error())?;

    // Git and GitHub run outside the engine lock. Do not publish a superseded
    // assignment's results or overwrite another refresh that finished first.
    let engine = app.engine.lock().unwrap();
    current.revalidate(&app, &engine, &id)?;
    if app.store.get_setting(&key).map_err(|_| storage_error())? != previous {
        return Err(conflict(
            "Another refresh updated the evidence. Reload to review it",
        ));
    }
    app.store
        .set_setting(&key, &value, &bundle.collected_at)
        .map_err(|_| storage_error())?;
    Ok(response(
        &current.review.assignment_id,
        Some(bundle),
        Some(head),
        &ticket(&engine, &id)?.reviews,
    ))
}
