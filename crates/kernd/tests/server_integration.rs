#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use futures::{SinkExt, StreamExt};
use kernd::VERSION;
use kernd::cli::Cli;
use kernd::config::resolve_config;
use kernd::server::{AppState, serve};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

const TOKEN: &str = "integration-token";
const TIMEOUT: Duration = Duration::from_secs(10);

struct TestServer {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    shutdown_tx: watch::Sender<bool>,
    handle: JoinHandle<Result<(), kernd::KerndError>>,
}

impl TestServer {
    fn ws_url(&self, query: &str) -> String {
        format!("ws://{}/ws{query}", self.addr)
    }
}

async fn start_server() -> TestServer {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback());
    let config = resolve_config(
        Cli::try_parse_from(["kernd", "--token", TOKEN, "--data-dir", "/tmp/unused"]).unwrap(),
        None,
    )
    .unwrap();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let state = AppState {
        token: Arc::new(config.token),
        shutdown_rx,
    };
    let (stop, stop_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(serve(listener, state, async move {
        let _ = stop_rx.await;
    }));
    TestServer {
        addr,
        stop,
        shutdown_tx,
        handle,
    }
}

type Client = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

async fn connect(url: &str, bearer: Option<&str>) -> Result<Client, WsError> {
    let mut request = url.into_client_request().unwrap();
    if let Some(bearer) = bearer {
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {bearer}")).unwrap(),
        );
    }
    let (client, _) = tokio::time::timeout(TIMEOUT, tokio_tungstenite::connect_async(request))
        .await
        .expect("connect timed out")?;
    Ok(client)
}

async fn request(client: &mut Client, text: &str) -> Value {
    client.send(Message::text(text)).await.unwrap();
    loop {
        let message = tokio::time::timeout(TIMEOUT, client.next())
            .await
            .expect("reply timed out")
            .expect("connection closed")
            .unwrap();
        if let Message::Text(reply) = message {
            return serde_json::from_str(reply.as_str()).unwrap();
        }
    }
}

fn assert_unauthorized(result: Result<Client, WsError>) {
    match result {
        Err(WsError::Http(response)) => assert_eq!(response.status(), 401),
        Err(other) => panic!("expected HTTP 401, got error {other}"),
        Ok(_) => panic!("expected HTTP 401, but the WebSocket opened"),
    }
}

#[tokio::test]
async fn ping_with_bearer_header() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    let reply = request(&mut client, r#"{"id":1,"method":"ping"}"#).await;
    assert_eq!(reply, json!({"id":1,"result":"pong"}));
}

#[tokio::test]
async fn ping_with_query_token() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(&format!("?token={TOKEN}")), None)
        .await
        .unwrap();
    let reply = request(&mut client, r#"{"id":1,"method":"ping"}"#).await;
    assert_eq!(reply, json!({"id":1,"result":"pong"}));
}

#[tokio::test]
async fn wrong_or_missing_token_is_401() {
    let server = start_server().await;
    assert_unauthorized(connect(&server.ws_url(""), None).await);
    assert_unauthorized(connect(&server.ws_url(""), Some("wrong")).await);
    assert_unauthorized(connect(&server.ws_url("?token=wrong"), None).await);
    assert_unauthorized(connect(&server.ws_url("?token="), None).await);
}

#[tokio::test]
async fn conflicting_bearer_and_query_is_401() {
    let server = start_server().await;
    assert_unauthorized(connect(&server.ws_url("?token=wrong"), Some(TOKEN)).await);
    assert_unauthorized(connect(&server.ws_url(&format!("?token={TOKEN}")), Some("wrong")).await);
}

#[tokio::test]
async fn errors_do_not_close_the_connection() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();

    let reply = request(&mut client, r#"{"id":2,"method":"nope"}"#).await;
    assert_eq!(reply["id"], json!(2));
    assert_eq!(reply["error"]["code"], json!("method_not_found"));

    let reply = request(&mut client, "not json").await;
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"]["code"], json!("parse_error"));

    let reply = request(&mut client, r#"{"id":3,"method":"ping"}"#).await;
    assert_eq!(reply, json!({"id":3,"result":"pong"}));
}

#[tokio::test]
async fn health_needs_no_auth() {
    let server = start_server().await;
    let mut stream = TcpStream::connect(server.addr).await.unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut raw = String::new();
    tokio::time::timeout(TIMEOUT, stream.read_to_string(&mut raw))
        .await
        .expect("health timed out")
        .unwrap();
    assert!(raw.starts_with("HTTP/1.1 200"), "{raw}");
    let body = raw.split("\r\n\r\n").nth(1).unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body, json!({"status":"ok","version":VERSION}));
}

#[tokio::test]
async fn shutdown_closes_open_sockets_and_stops_serving() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    let reply = request(&mut client, r#"{"id":1,"method":"ping"}"#).await;
    assert_eq!(reply["result"], json!("pong"));

    server.shutdown_tx.send(true).unwrap();
    server.stop.send(()).unwrap();

    let closed = tokio::time::timeout(TIMEOUT, async {
        loop {
            match client.next().await {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "client never saw the close");

    let result = tokio::time::timeout(TIMEOUT, server.handle)
        .await
        .expect("serve did not finish")
        .unwrap();
    assert!(result.is_ok());
}
