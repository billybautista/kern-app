use std::future::Future;
use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::VERSION;
use crate::auth::authorize;
use crate::config::AuthToken;
use crate::error::KerndError;
use crate::rpc::{Connection, Outcome, RpcContext};
use crate::secrets::redact_notification;

/// WebSocket close code 1001: the server is going away.
const CLOSE_GOING_AWAY: u16 = 1001;
/// WebSocket close code 1008: policy violation (incompatible protocol version).
const CLOSE_POLICY_VIOLATION: u16 = 1008;

#[derive(Clone)]
pub struct AppState {
    pub token: Arc<AuthToken>,
    /// Flips to `true` when open sockets must close.
    pub shutdown_rx: watch::Receiver<bool>,
    /// Shared RPC context (`ServerInfo`, SQLite `Store`, `EventBus` and `SecretRegistry`).
    pub rpc: Arc<RpcContext>,
}

pub fn router(state: AppState) -> Router {
    let ws = Router::new()
        .route("/ws", get(ws_upgrade))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));
    Router::new()
        .route("/health", get(health))
        .merge(ws)
        .with_state(state)
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok", "version": VERSION}))
}

/// Runs before the upgrade extractor, so a rejected client never gets a
/// WebSocket. It must not log the URI or headers: they carry the token.
async fn require_token(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if authorize(request.headers(), request.uri().query(), &state.token) {
        next.run(request).await
    } else {
        tracing::debug!("ws auth rejected");
        StatusCode::UNAUTHORIZED.into_response()
    }
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state.shutdown_rx, state.rpc))
}

async fn handle_socket(
    mut socket: WebSocket,
    mut shutdown_rx: watch::Receiver<bool>,
    rpc: Arc<RpcContext>,
) {
    tracing::debug!("ws connection opened");
    let _client = rpc.clients.connect();
    let mut connection = Connection::default();
    let mut event_rx = rpc.events.subscribe();
    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                // A closed channel also means the server is going away.
                let _ = changed;
                let frame = CloseFrame {
                    code: CLOSE_GOING_AWAY,
                    reason: "shutting down".into(),
                };
                if let Err(err) = socket.send(Message::Close(Some(frame))).await {
                    tracing::debug!(error = %err, "failed to send close frame");
                }
                break;
            }
            published = event_rx.recv() => {
                match published {
                    Ok(event) => {
                        if connection.should_receive(&event.topics) {
                            let safe_notification =
                                redact_notification(event.notification, &rpc.secrets);
                            if let Ok(envelope) = safe_notification.into_envelope()
                                && let Ok(text) = serde_json::to_string(&envelope)
                                && let Err(err) = socket.send(Message::Text(text.into())).await
                            {
                                tracing::debug!(error = %err, "ws notification send failed");
                                break;
                            }
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::debug!(skipped, "ws notification receiver lagged");
                    }
                    Err(RecvError::Closed) => {}
                }
            }
            incoming = socket.recv() => {
                let outcome = match incoming {
                    Some(Ok(Message::Text(text))) => connection.handle_text(text.as_str(), &rpc).await,
                    Some(Ok(Message::Binary(_))) => connection.handle_binary(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        tracing::debug!(error = %err, "ws receive failed");
                        break;
                    }
                };
                match outcome {
                    Outcome::Silent => {}
                    Outcome::Reply(reply) => {
                        if let Err(err) = socket.send(Message::Text(reply.into())).await {
                            tracing::debug!(error = %err, "ws send failed");
                            break;
                        }
                    }
                    Outcome::ReplyAndClose(reply) => {
                        if let Err(err) = socket.send(Message::Text(reply.into())).await {
                            tracing::debug!(error = %err, "ws send failed");
                            break;
                        }
                        let frame = CloseFrame {
                            code: CLOSE_POLICY_VIOLATION,
                            reason: "protocol version mismatch".into(),
                        };
                        if let Err(err) = socket.send(Message::Close(Some(frame))).await {
                            tracing::debug!(error = %err, "failed to send close frame");
                        }
                        break;
                    }
                }
            }
        }
    }
    tracing::debug!("ws connection closed");
}

pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), KerndError> {
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}
