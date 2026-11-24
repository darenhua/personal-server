//! Durable outbound WebSocket link to the upstream (AWS) server.
//!
//! - Reconnects forever with exponential backoff (1s → 60s, plus jitter).
//! - Sends a ping every 20s; if nothing is heard for 60s, the link is
//!   treated as dead and re-dialed (catches silently dropped NAT/Wi-Fi links).
//! - Forwards local events (webhooks) upstream; messages from upstream are
//!   put on the local bus as kind "upstream" (and never echoed back).

use std::{error::Error, sync::atomic::Ordering, time::Duration};

use futures_util::{SinkExt, StreamExt};
use tokio::{sync::broadcast, time::Instant};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message,
};

use crate::{AppState, Event, UP_CONNECTED, UP_CONNECTING, now_ms};

type BoxErr = Box<dyn Error + Send + Sync>;
type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

const PING_EVERY: Duration = Duration::from_secs(20);
const DEAD_AFTER: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

pub async fn run(url: String, s: AppState) {
    let mut backoff = Duration::from_secs(1);
    loop {
        s.upstream.store(UP_CONNECTING, Ordering::Relaxed);
        tracing::info!(%url, "connecting upstream");
        match connect_async(url.as_str()).await {
            Ok((ws, _)) => {
                s.upstream.store(UP_CONNECTED, Ordering::Relaxed);
                tracing::info!("upstream connected");
                backoff = Duration::from_secs(1);
                if let Err(e) = session(ws, &s).await {
                    tracing::warn!(error = %e, "upstream link lost");
                }
            }
            Err(e) => tracing::warn!(error = %e, "upstream connect failed"),
        }
        s.upstream.store(UP_CONNECTING, Ordering::Relaxed);
        let wait = backoff + Duration::from_millis(now_ms() % 1000);
        tracing::info!(retry_in_ms = wait.as_millis() as u64, "upstream reconnect scheduled");
        tokio::time::sleep(wait).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn session(ws: Ws, s: &AppState) -> Result<(), BoxErr> {
    let (mut sink, mut stream) = ws.split();
    let mut rx = s.tx.subscribe();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut last_heard = Instant::now();

    loop {
        tokio::select! {
            _ = ping.tick() => {
                if last_heard.elapsed() > DEAD_AFTER {
                    return Err("no traffic from upstream for 60s".into());
                }
                sink.send(Message::Ping(Vec::new().into())).await?;
            }
            ev = rx.recv() => match ev {
                Ok(ev) if ev.kind != "upstream" => {
                    sink.send(Message::Text(serde_json::to_string(&ev)?.into())).await?;
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(skipped = n, "upstream forwarder lagged, events dropped");
                }
                Err(e) => return Err(e.into()),
            },
            msg = stream.next() => {
                last_heard = Instant::now();
                match msg {
                    None => return Err("upstream closed the connection".into()),
                    Some(Err(e)) => return Err(e.into()),
                    Some(Ok(Message::Close(_))) => return Err("upstream sent close".into()),
                    Some(Ok(Message::Text(t))) => {
                        let payload = serde_json::from_str(t.as_str())
                            .unwrap_or_else(|_| serde_json::Value::String(t.to_string()));
                        let _ = s.tx.send(Event {
                            kind: "upstream".into(),
                            source: "upstream".into(),
                            received_at_ms: now_ms(),
                            payload,
                        });
                    }
                    Some(Ok(_)) => {} // pong/ping/binary: liveness only
                }
            }
        }
    }
}
