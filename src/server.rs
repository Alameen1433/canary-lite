//! Responses depend on the requested format, never on token validity.

use std::{io, net::SocketAddr, sync::Arc};

use axum::{
    Router,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{Html, IntoResponse},
};
use ipnet::IpNet;
use jiff::Timestamp;
use tokio::net::TcpListener;

use crate::{client_ip::client_ip, db::Db, token::Secret};

const PIXEL: &[u8] = include_bytes!("docx/pixel.gif");
const MAX_USER_AGENT_CHARS: usize = 256;
const PAGE: &str = "<!doctype html><title>404 Not Found</title><h1>404 Not Found</h1>";

#[derive(Clone)]
struct AppState {
    db: Db,
    // `Arc` is a shared pointer: axum clones the state for every request, and
    // this copies the pointer rather than the list.
    trusted_proxies: Arc<[IpNet]>,
}

/// Serves requests on `listener` until the process stops.
pub async fn serve(listener: TcpListener, db: Db, trusted_proxies: Vec<IpNet>) -> io::Result<()> {
    let state = AppState {
        db,
        trusted_proxies: trusted_proxies.into(),
    };
    // Only a fallback, no routes: every path and method takes the same route.
    let app = Router::new().fallback(handle).with_state(state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

async fn handle(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    let path = uri.path().trim_matches('/');
    let image = path.strip_suffix(".gif");
    if let Some(secret) = Secret::parse(image.unwrap_or(path)) {
        // The visitor sees the same page even if this fails.
        if let Err(error) = record(&state, peer, &secret, &headers).await {
            tracing::error!(%error, "could not record a request");
        }
    }
    // Cached responses would hide repeat visits.
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    if image.is_some() {
        return (no_store, [(header::CONTENT_TYPE, "image/gif")], PIXEL).into_response();
    }
    (StatusCode::NOT_FOUND, no_store, Html(PAGE)).into_response()
}

async fn record(
    state: &AppState,
    peer: SocketAddr,
    secret: &Secret,
    headers: &HeaderMap,
) -> sqlx::Result<()> {
    let Some(token_id) = state.db.find_active_token(secret).await? else {
        return Ok(());
    };
    let ip = client_ip(peer.ip(), headers, &state.trusted_proxies);
    let user_agent = headers.get(header::USER_AGENT).map(|value| {
        String::from_utf8_lossy(value.as_bytes())
            .chars()
            .take(MAX_USER_AGENT_CHARS)
            .collect::<String>()
    });
    let now = Timestamp::now().as_second();
    let outcome = state
        .db
        .record_hit(token_id, ip, user_agent.as_deref(), now)
        .await?;
    // Log the token ID only, never the secret, path or address.
    tracing::info!(token_id, ?outcome, "token hit");
    Ok(())
}
