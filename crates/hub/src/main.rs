//! hub: one process that serves the React dashboard, a small JSON API,
//! a WebSocket event stream for browsers, public webhook endpoints, and a
//! durable outbound WebSocket link to the upstream (AWS) server.

mod upstream;

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing_subscriber::EnvFilter;

/// Every message on the internal bus, and every message sent to browsers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    /// "hello" | "webhook" | "upstream"
    pub kind: String,
    pub source: String,
    pub received_at_ms: u64,
    pub payload: serde_json::Value,
}

pub const UP_DISABLED: u8 = 0;
pub const UP_CONNECTING: u8 = 1;
pub const UP_CONNECTED: u8 = 2;

#[derive(Clone)]
pub struct AppState {
    pub tx: broadcast::Sender<Event>,
    pub upstream: Arc<AtomicU8>,
    started: Instant,
    clients: Arc<AtomicUsize>,
    hook_secret: Option<Arc<str>>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let _ = rustls::crypto::ring::default_provider().install_default();

    let addr: SocketAddr = env_or("HUB_ADDR", "0.0.0.0:8080")
        .parse()
        .expect("HUB_ADDR must look like 0.0.0.0:8080");
    let web_dir = PathBuf::from(env_or("HUB_WEB_DIR", "web/dist"));
    let hook_secret: Option<Arc<str>> = std::env::var("HOOK_SECRET")
        .ok()
        .filter(|s| !s.is_empty())
        .map(Arc::from);
    if hook_secret.is_none() {
        tracing::warn!("HOOK_SECRET not set: all webhooks will be rejected");
    }

    let (tx, _) = broadcast::channel(256);
    let state = AppState {
        tx,
        upstream: Arc::new(AtomicU8::new(UP_DISABLED)),
        started: Instant::now(),
        clients: Arc::new(AtomicUsize::new(0)),
        hook_secret,
    };

    match std::env::var("UPSTREAM_URL").ok().filter(|u| !u.is_empty()) {
        Some(url) => {
            tokio::spawn(upstream::run(url, state.clone()));
        }
        None => tracing::info!("UPSTREAM_URL not set: upstream link disabled"),
    }

    let index = web_dir.join("index.html");
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/hooks/{source}", post(webhook))
        .route("/ws", get(ws_handler))
        .fallback_service(ServeDir::new(&web_dir).fallback(ServeFile::new(index)))
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("cannot bind {addr}: {e}"));
    tracing::info!(%addr, web_dir = %web_dir.display(), "hub listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server error");
}

async fn health(State(s): State<AppState>) -> Json<serde_json::Value> {
    let upstream = match s.upstream.load(Ordering::Relaxed) {
        UP_CONNECTED => "connected",
        UP_CONNECTING => "connecting",
        _ => "disabled",
    };
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_s": s.started.elapsed().as_secs(),
        "ws_clients": s.clients.load(Ordering::Relaxed),
        "upstream": upstream,
    }))
}

#[derive(Deserialize)]
struct HookQuery {
    secret: Option<String>,
}

/// POST /hooks/{source}  — authenticated by HOOK_SECRET, sent either as the
/// `X-Hook-Secret` header or a `?secret=` query parameter.
async fn webhook(
    State(s): State<AppState>,
    Path(source): Path<String>,
    Query(q): Query<HookQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(expected) = s.hook_secret.as_deref() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "webhooks disabled").into_response();
    };
    let valid_name = !source.is_empty()
        && source.len() <= 64
        && source
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid_name {
        return (StatusCode::BAD_REQUEST, "bad source name").into_response();
    }
    let given = headers
        .get("x-hook-secret")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or(q.secret);
    let authorized = given
        .as_deref()
        .is_some_and(|g| constant_time_eq(g.as_bytes(), expected.as_bytes()));
    if !authorized {
        tracing::warn!(%source, "webhook rejected: bad or missing secret");
        return (StatusCode::UNAUTHORIZED, "bad secret").into_response();
    }

    let payload = serde_json::from_slice(&body).unwrap_or_else(|_| {
        serde_json::Value::String(String::from_utf8_lossy(&body).into_owned())
    });
    tracing::info!(%source, bytes = body.len(), "webhook received");
    let _ = s.tx.send(Event {
        kind: "webhook".into(),
        source,
        received_at_ms: now_ms(),
        payload,
    });
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn ws_handler(ws: WebSocketUpgrade, State(s): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| browser_client(socket, s))
}

/// One connected browser: push every bus event to it until it disconnects.
async fn browser_client(mut socket: WebSocket, s: AppState) {
    s.clients.fetch_add(1, Ordering::Relaxed);
    let mut rx = s.tx.subscribe();
    let hello = Event {
        kind: "hello".into(),
        source: "hub".into(),
        received_at_ms: now_ms(),
        payload: json!({ "version": env!("CARGO_PKG_VERSION") }),
    };
    let hello = serde_json::to_string(&hello).unwrap_or_default();

    if socket.send(Message::Text(hello.into())).await.is_ok() {
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(ev) => {
                        let text = serde_json::to_string(&ev).unwrap_or_default();
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(skipped = n, "browser client too slow, events dropped");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                msg = socket.recv() => match msg {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
            }
        }
    }
    s.clients.fetch_sub(1, Ordering::Relaxed);
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    tracing::info!("shutdown signal received");
}
