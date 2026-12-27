//! Only the control plane mounts /api/signups. The listener shared with
//! colleagues gets its own router, web entry point, and response projection.
use super::{
    AxumPath, Extension, HeaderMap, Html, IntoResponse, Json, Response, Router, SharedAppState,
    SqliteStore, State, StatusCode, get, header,
};
use crate::core::signup::{Error, Manage, Organizer, Participant, Respond};
use axum::extract::DefaultBodyLimit;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, sync::Arc};
use tokio::net::TcpListener;

#[derive(Clone)]
struct SignupOrigin(String);

pub(super) fn management() -> Router<SharedAppState> {
    Router::new()
        .route("/api/signups", get(list).post(create))
        .route("/api/signups/{id}", get(read).post(change))
        .layer(DefaultBodyLimit::max(8 * 1024))
        .layer(axum::middleware::map_response(no_cache))
}

pub fn build_signup_router(store: Arc<SqliteStore>) -> Router {
    Router::new()
        .route("/join", get(page))
        .route("/assets/{asset}", get(asset))
        .route("/api/join", get(mine).post(respond))
        .layer(DefaultBodyLimit::max(2 * 1024))
        .layer(axum::middleware::map_response(no_cache))
        .with_state(store)
}

// Default to loopback, independent of how the control plane was configured.
// Keep the same port across restarts if available; never take the console down
// because an unrelated application happens to be using the next port.
pub async fn serve_signups(
    router: Router,
    store: Arc<SqliteStore>,
    console: SocketAddr,
    addr: Option<SocketAddr>,
) -> anyhow::Result<Router> {
    let listener = match addr {
        Some(addr) => {
            anyhow::ensure!(
                !addr.ip().is_unspecified(),
                "Use the specific address colleagues can reach for --signup-addr"
            );
            TcpListener::bind(addr).await?
        }
        None => match TcpListener::bind(("127.0.0.1", console.port().wrapping_add(1))).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
        },
    };
    let origin = format!("http://{}", listener.local_addr()?);
    println!("Nexus signup pages listening on {origin}");
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, build_signup_router(store)).await {
            eprintln!("Signup server stopped: {e}");
        }
    });
    Ok(router.layer(Extension(SignupOrigin(origin))))
}

async fn page() -> Response {
    match std::fs::read_to_string("web/dist/join.html") {
        Ok(html) => Html(html).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "报名页还没有构建，请联系组织者",
        )
            .into_response(),
    }
}

async fn asset(AxumPath(file): AxumPath<String>) -> Response {
    // Never fall back to the management console or its bundles.
    if !file
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        || !std::fs::read_to_string("web/dist/join.html")
            .is_ok_and(|html| html.contains(&format!("\"/assets/{file}\"")))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    super::handle_web_asset(AxumPath(file)).await
}

async fn no_cache(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::Identity => StatusCode::FORBIDDEN,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Missing => StatusCode::NOT_FOUND,
            Self::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(serde_json::json!({"error":self.to_string()}))).into_response()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    demo: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change<T> {
    revision: u64,
    change: T,
}

async fn list(
    State(app): State<SharedAppState>,
    origin: Option<Extension<SignupOrigin>>,
) -> Result<Json<serde_json::Value>, Error> {
    Ok(Json(serde_json::json!({
        "sheets": app.store.signup_list()?,
        "origin": origin.map(|Extension(origin)| origin.0),
    })))
}

async fn create(
    State(app): State<SharedAppState>,
    Json(body): Json<Create>,
) -> Result<Json<Organizer>, Error> {
    app.store.create_signup(&body.prompt, body.demo).map(Json)
}

async fn read(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<Organizer>, Error> {
    app.store.manage_signup(id, None).map(Json)
}

async fn change(
    State(app): State<SharedAppState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<Change<Manage>>,
) -> Result<Json<Organizer>, Error> {
    app.store
        .manage_signup(id, Some((body.revision, body.change)))
        .map(Json)
}

fn identity(headers: &HeaderMap) -> Result<(&str, String), Error> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| s.len() == 48)
        .ok_or(Error::Missing)?;
    let key = headers
        .get("x-signup-key")
        .and_then(|v| v.to_str().ok())
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or(Error::Identity)?;
    Ok((
        token,
        Sha256::digest(key.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

async fn mine(
    State(store): State<Arc<SqliteStore>>,
    headers: HeaderMap,
) -> Result<Json<Participant>, Error> {
    let (token, owner) = identity(&headers)?;
    store.participate(token, &owner, None).map(Json)
}

async fn respond(
    State(store): State<Arc<SqliteStore>>,
    headers: HeaderMap,
    Json(body): Json<Change<Respond>>,
) -> Result<Json<Participant>, Error> {
    let (token, owner) = identity(&headers)?;
    store
        .participate(token, &owner, Some((body.revision, body.change)))
        .map(Json)
}
