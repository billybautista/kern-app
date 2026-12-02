#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use futures::{SinkExt, StreamExt};
use kernd::VERSION;
use kernd::cli::Cli;
use kernd::config::resolve_config;
use kernd::rpc::{RpcContext, ServerInfo};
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
    _data_dir: tempfile::TempDir,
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
    let data_dir = tempfile::tempdir().unwrap();
    let store = store::Store::open(&data_dir.path().join("kern.db"))
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let state = AppState {
        token: Arc::new(config.token),
        shutdown_rx,
        rpc: Arc::new(RpcContext {
            info: ServerInfo {
                data_dir: "/tmp/unused/Application Support/Kérn".into(),
                logs_dir: "/tmp/unused/Application Support/Kérn/logs".into(),
            },
            store,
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
        _data_dir: data_dir,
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

#[tokio::test]
async fn workspace_rpc_full_flow_for_all_seven_methods() {
    let server = start_server().await;
    let mut client = connect(&server.ws_url(""), Some(TOKEN)).await.unwrap();
    handshake(&mut client).await;

    let fixture = tempfile::tempdir().unwrap();
    let web_dir = fixture.path().join("web");
    std::fs::create_dir_all(web_dir.join(".git")).unwrap();
    std::fs::write(web_dir.join("pnpm-lock.yaml"), "").unwrap();
    std::fs::write(
        web_dir.join("package.json"),
        r#"{"name":"web","scripts":{"dev":"vite","test":"vitest run"},"devDependencies":{"vite":"^6.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(web_dir.join(".env.local"), "IGNORED=secret\n").unwrap();

    let api_dir = fixture.path().join("api");
    std::fs::create_dir_all(api_dir.join(".git")).unwrap();
    std::fs::write(api_dir.join("Cargo.toml"), "[package]\nname = \"api\"\n").unwrap();

    let standalone_dir = tempfile::tempdir().unwrap();
    let go_dir = standalone_dir.path().join("worker");
    std::fs::create_dir_all(go_dir.join(".git")).unwrap();
    std::fs::write(go_dir.join("go.mod"), "module example.com/worker\n").unwrap();

    // 1. workspace.detect previews without saving.
    let detect_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "workspace.detect",
            "params": { "rootPath": fixture.path().to_string_lossy() }
        })
        .to_string(),
    )
    .await;
    let detected = detect_reply["result"]["repositories"].as_array().unwrap();
    assert_eq!(detected.len(), 2);

    // Confirm workspace.list is still empty after workspace.detect.
    let list_empty = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":11,"method":"workspace.list"}"#,
    )
    .await;
    assert_eq!(list_empty["result"]["workspaces"], json!([]));

    // 2. workspace.create auto-detects repositories from rootPath when omitted.
    let create_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "workspace.create",
            "params": {
                "name": "Demo Workspace",
                "rootPath": fixture.path().to_string_lossy()
            }
        })
        .to_string(),
    )
    .await;
    let ws_id = create_reply["result"]["id"].as_str().unwrap().to_owned();
    let created_repos = create_reply["result"]["repositories"].as_array().unwrap();
    assert_eq!(created_repos.len(), 2);
    let web_repo_id = created_repos.iter().find(|r| r["name"] == "web").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. workspace.list returns the created workspace summary.
    let list_reply = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":13,"method":"workspace.list"}"#,
    )
    .await;
    let workspaces = list_reply["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["id"], json!(ws_id));
    assert_eq!(workspaces[0]["repositoryCount"], json!(2));

    // 4. workspace.get returns full detail.
    let get_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "workspace.get",
            "params": { "id": ws_id }
        })
        .to_string(),
    )
    .await;
    assert_eq!(get_reply["result"]["name"], json!("Demo Workspace"));
    assert_eq!(
        get_reply["result"]["repositories"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 5. workspace.update renames workspace and updates a repository.
    let update_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "workspace.update",
            "params": {
                "id": ws_id,
                "name": "Renamed Workspace",
                "repositories": [{
                    "id": web_repo_id,
                    "name": "frontend",
                    "port": 4173
                }]
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(update_reply["result"]["name"], json!("Renamed Workspace"));
    let updated_web = update_reply["result"]["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == web_repo_id)
        .unwrap();
    assert_eq!(updated_web["name"], json!("frontend"));
    assert_eq!(updated_web["port"], json!(4173));

    // 6. repo.add adds a standalone repo with auto-detected stack and rejects duplicates.
    let add_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "repo.add",
            "params": {
                "workspaceId": ws_id,
                "path": go_dir.to_string_lossy()
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(add_reply["result"]["name"], json!("worker"));
    assert_eq!(add_reply["result"]["stack"], json!("go"));
    assert_eq!(add_reply["result"]["packageManager"], json!("go"));
    let go_repo_id = add_reply["result"]["id"].as_str().unwrap().to_owned();

    let dup_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "repo.add",
            "params": {
                "workspaceId": ws_id,
                "path": go_dir.to_string_lossy()
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(dup_reply["error"]["code"], json!(-32004));

    let bad_path_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 18,
            "method": "repo.add",
            "params": {
                "workspaceId": ws_id,
                "path": "/definitely/does/not/exist/kern-test"
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(bad_path_reply["error"]["code"], json!(-32005));

    // 7. repo.remove deletes the repo and returns -32003 when called again.
    let remove_reply = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "repo.remove",
            "params": {
                "workspaceId": ws_id,
                "repoId": go_repo_id
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        remove_reply["result"],
        json!({
            "workspaceId": ws_id,
            "repoId": go_repo_id,
            "removed": true
        })
    );

    let remove_again = request(
        &mut client,
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "repo.remove",
            "params": {
                "workspaceId": ws_id,
                "repoId": go_repo_id
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(remove_again["error"]["code"], json!(-32003));

    let missing_ws = request(
        &mut client,
        r#"{"jsonrpc":"2.0","id":21,"method":"workspace.get","params":{"id":"nonexistent"}}"#,
    )
    .await;
    assert_eq!(missing_ws["error"]["code"], json!(-32003));
}
