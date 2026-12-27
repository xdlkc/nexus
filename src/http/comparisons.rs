use super::{AxumPath, Json, Router, SharedAppState, State, StatusCode, get, header};
use crate::core::comparisons::{Comparison, Error, Side, Start, Update};
use axum::response::{Html, IntoResponse, Response};
use serde_json::{Value, json};

pub(super) fn routes() -> Router<SharedAppState> {
    Router::new()
        .route("/api/comparisons", get(list).post(start))
        .route("/api/comparisons/{id}", get(read).post(change))
        .route("/api/comparisons/{id}/{side}/{version}", get(preview))
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Error::Invalid(reason) => (StatusCode::BAD_REQUEST, reason),
            Error::Missing => (StatusCode::NOT_FOUND, "找不到这份对照或版本"),
            Error::Conflict => (
                StatusCode::CONFLICT,
                "这份对照已经变了，请重新载入后再选位置",
            ),
            Error::Storage => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "暂时无法读写对照，请重试",
            ),
        };
        (status, Json(json!({ "ok": false, "error": message }))).into_response()
    }
}

fn detail(comparison: Comparison) -> Json<Value> {
    Json(json!({ "ok": true, "comparison": comparison }))
}

async fn list(State(app): State<SharedAppState>) -> Result<Json<Value>, Error> {
    Ok(Json(
        json!({ "ok": true, "items": app.store.comparisons()? }),
    ))
}

async fn start(
    State(app): State<SharedAppState>,
    Json(request): Json<Start>,
) -> Result<Json<Value>, Error> {
    app.store.start_comparison(request).map(detail)
}

async fn read(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, Error> {
    app.store.comparison(&id).map(detail)
}

async fn change(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<String>,
    Json(request): Json<Update>,
) -> Result<Json<Value>, Error> {
    app.store.change_comparison(&id, request).map(detail)
}

async fn preview(
    State(app): State<SharedAppState>,
    AxumPath((id, side, version)): AxumPath<(String, Side, usize)>,
) -> Result<impl IntoResponse, Error> {
    let comparison = app.store.comparison(&id)?;
    let template = app.store.comparison_template(&comparison.template)?;
    let html = comparison.render(&template, side, version)?;
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'self'",
            ),
        ],
        Html(html),
    ))
}
