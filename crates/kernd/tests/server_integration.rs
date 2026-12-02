#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use futures::{SinkExt, StreamExt};
use kernd::VERSION;
use kernd::cli::Cli;
use kernd::config::resolve_config;
use kernd::rpc::ServerInfo;
use kernd::server::{AppState, serve};
use protocol::PROTOCOL_VERSION;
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
const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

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
        info: Arc::new(ServerInfo {
            data_dir: "/tmp/unused/Application Support/Kérn".into(),
            logs_dir: "/tmp/unused/Application Support/Kérn/logs".into(),
        }),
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

/// Completes the protocol handshake with the server's own version.
async fn handshake(client: &mut Client) {
    let reply = request(
        client,
        &json!({
            "jsonrpc":"2.0",
            "id":0,
            "method":"handshake",
            "params":{"protocolVersion":PROTOCOL_VERSION}
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        reply,
        json!({
            "jsonrpc":"2.0",
            "id":0,
            "result":{"protocolVersion":PROTOCOL_VERSION,"serverVersion":VERSION}
        })
    );
}

async fn closes_within_timeout(client: &mut Client) -> Option<u16> {
    tokio::time::timeout(TIMEOUT, async {
        loop {
            match client.next().await {
                Some(Ok(Message::Close(frame))) => return frame.map(|f| u16::from(f.code)),
                None | Some(Err(_)) => return None,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await
    .expect("client never saw the close")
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
    handshake(&mut client).await;
    let reply = request(&mut client, PING).await;
    assert_eq!(reply, json!({"jsonrpc":"2.0","id":1,"result":"pong"}));
}

#[tokio::test]
async fn ping_with_query_token() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(&format!("?token={TOKEN}")), None)
        .await
        .unwrap();
    handshake(&mut client).await;
    let reply = request(&mut client, PING).await;
    assert_eq!(reply, json!({"jsonrpc":"2.0","id":1,"result":"pong"}));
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
    handshake(&mut client).await;

    let reply = request(&mut client, r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#).await;
    assert_eq!(reply["id"], json!(2));
    assert_eq!(reply["error"]["code"], json!(-32601));

    let reply = request(&mut client, "not json").await;
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"]["code"], json!(-32700));

    let reply = request(&mut client, r#"{"id":4,"method":"ping"}"#).await;
    assert_eq!(reply["id"], json!(4));
    assert_eq!(reply["error"]["code"], json!(-32600));

    let reply = request(&mut client, "[]").await;
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"]["code"], json!(-32600));

    let reply = request(&mut client, PING).await;
    assert_eq!(reply, json!({"jsonrpc":"2.0","id":1,"result":"pong"}));
}

#[tokio::test]
async fn binary_frames_get_a_parse_error_and_the_connection_stays_open() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    client
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    let reply = loop {
        if let Message::Text(text) = client.next().await.unwrap().unwrap() {
            break serde_json::from_str::<Value>(text.as_str()).unwrap();
        }
    };
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(reply["error"]["code"], json!(-32700));
    handshake(&mut client).await;
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["result"], json!("pong"));
}

#[tokio::test]
async fn system_info_reports_version_and_paths() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    handshake(&mut client).await;
    let reply = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":"info","method":"system.info"}"#,
    )
    .await;
    assert_eq!(
        reply,
        json!({
            "jsonrpc":"2.0",
            "id":"info",
            "result":{
                "version":VERSION,
                "protocolVersion":PROTOCOL_VERSION,
                "dataDir":"/tmp/unused/Application Support/Kérn",
                "logsDir":"/tmp/unused/Application Support/Kérn/logs"
            }
        })
    );
    assert!(!reply.to_string().contains(TOKEN));
}

#[tokio::test]
async fn request_before_handshake_is_rejected_and_the_connection_stays_open() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["id"], json!(1));
    assert_eq!(reply["error"]["code"], json!(-32000));
    assert!(reply.get("result").is_none());

    handshake(&mut client).await;
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["result"], json!("pong"));
}

#[tokio::test]
async fn wrong_protocol_version_replies_with_the_supported_one_and_closes() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    let reply = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":999}}"#,
    )
    .await;
    assert_eq!(reply["error"]["code"], json!(-32001));
    assert_eq!(
        reply["error"]["data"],
        json!({"supportedVersion":PROTOCOL_VERSION,"receivedVersion":999})
    );
    assert_eq!(closes_within_timeout(&mut client).await, Some(1008));
}

#[tokio::test]
async fn repeated_handshake_is_rejected() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    handshake(&mut client).await;
    let reply = request(
        &mut client,
        &json!({
            "jsonrpc":"2.0","id":2,"method":"handshake",
            "params":{"protocolVersion":PROTOCOL_VERSION}
        })
        .to_string(),
    )
    .await;
    assert_eq!(reply["error"]["code"], json!(-32002));
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["result"], json!("pong"));
}

#[tokio::test]
async fn client_notifications_get_no_reply() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    client
        .send(Message::text(r#"{"jsonrpc":"2.0","method":"nope"}"#))
        .await
        .unwrap();
    client
        .send(Message::text(r#"{"jsonrpc":"2.0","method":"ping"}"#))
        .await
        .unwrap();
    // The next reply must belong to the request, not to the notifications.
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["id"], json!(1));
    assert_eq!(reply["error"]["code"], json!(-32000));
}

#[tokio::test]
async fn subscriptions_are_idempotent_and_validate_topics() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    handshake(&mut client).await;
    for _ in 0..2 {
        let reply = request(
            &mut client,
            r#"{"jsonrpc":"2.0","id":1,"method":"subscribe","params":{"topic":"feature:f1"}}"#,
        )
        .await;
        assert_eq!(reply["result"], json!({"topics":["feature:f1"]}));
    }
    let reply = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":2,"method":"subscribe","params":{"topic":"feature:"}}"#,
    )
    .await;
    assert_eq!(reply["error"]["code"], json!(-32602));
    for _ in 0..2 {
        let reply = request(
            &mut client,
            r#"{"jsonrpc":"2.0","id":3,"method":"unsubscribe","params":{"topic":"feature:f1"}}"#,
        )
        .await;
        assert_eq!(reply["result"], json!({"topics":[]}));
    }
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

async fn shutdown_closes_and_stops(server: TestServer, mut client: Client) {
    server.shutdown_tx.send(true).unwrap();
    server.stop.send(()).unwrap();

    assert_eq!(closes_within_timeout(&mut client).await, Some(1001));

    let result = tokio::time::timeout(TIMEOUT, server.handle)
        .await
        .expect("serve did not finish")
        .unwrap();
    assert!(result.is_ok());
}

#[tokio::test]
async fn shutdown_closes_open_sockets_and_stops_serving() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    handshake(&mut client).await;
    let reply = request(&mut client, PING).await;
    assert_eq!(reply["result"], json!("pong"));
    shutdown_closes_and_stops(server, client).await;
}

#[tokio::test]
async fn shutdown_closes_sockets_that_never_did_the_handshake() {
    let server = start_server().await;
    let client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    shutdown_closes_and_stops(server, client).await;
}
