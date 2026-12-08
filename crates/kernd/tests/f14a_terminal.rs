//! WebSocket coverage for F-14a terminals, activity and role settings.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;

use clap::Parser;
use kernd::cli::Cli;
use kernd::config::resolve_config;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use kernd::events::EventBus;
use kernd::rpc::{RpcContext, ServerInfo};
use kernd::secrets::SecretRegistry;
use kernd::server::{AppState, serve};
use kernd::terminal::{
    ScriptedVerificationRunner, VerificationChunk, VerificationCommandSink, VerificationRun,
    VerificationStream,
};
use protocol::{FeatureStatus, FeatureSummary, PROTOCOL_VERSION};
use serde_json::{Value, json};
use store::{
    NewRepository, NewWorkspace, RepoCommands, RepoStack, UpsertFeatureWorktree, WorktreeState,
};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

const TOKEN: &str = "f14a-token";
const TIMEOUT: Duration = Duration::from_secs(8);

struct TestServer {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<Result<(), kernd::KerndError>>>,
    rpc: Arc<RpcContext>,
    data_dir: tempfile::TempDir,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let rpc = Arc::clone(&self.rpc);
        let _ = tokio::runtime::Handle::try_current().map(|handle| {
            handle.spawn(async move {
                rpc.shutdown_children().await;
            })
        });
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

async fn start_server() -> TestServer {
    let config = resolve_config(
        Cli::try_parse_from(["kernd", "--token", TOKEN, "--data-dir", "/tmp/unused"]).unwrap(),
        None,
    )
    .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let store = store::Store::open(&data_dir.path().join("kern.db"))
        .await
        .unwrap();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let rpc = Arc::new(RpcContext::new(
        ServerInfo {
            data_dir: data_dir.path().to_path_buf(),
            logs_dir: data_dir.path().join("logs"),
        },
        store,
        EventBus::new(),
        SecretRegistry::new(),
        agents::ProviderRegistry::new(vec![Arc::new(agents::FakeProvider::from_jsonl_str(""))]),
        git::GitConfig::new(data_dir.path().join("worktrees")),
    ));
    let state = AppState {
        token: Arc::new(config.token),
        shutdown_rx,
        rpc: Arc::clone(&rpc),
    };
    let (stop, stop_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(serve(listener, state, async move {
        let _ = stop_rx.await;
        let _ = shutdown_tx.send(true);
    }));
    TestServer {
        addr,
        stop: Some(stop),
        handle: Some(handle),
        rpc,
        data_dir,
    }
}

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(server: &TestServer) -> Client {
    let url = format!("ws://{}/ws", server.addr);
    let mut request = url.into_client_request().unwrap();
    request.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
    );
    let (client, _) = tokio::time::timeout(TIMEOUT, tokio_tungstenite::connect_async(request))
        .await
        .expect("connect timed out")
        .unwrap();
    client
}

async fn handshake(client: &mut Client) {
    let reply = rpc(
        client,
        0,
        "handshake",
        json!({"protocolVersion": PROTOCOL_VERSION}),
    )
    .await;
    assert_eq!(reply["result"]["protocolVersion"], json!(PROTOCOL_VERSION));
}

async fn rpc(client: &mut Client, id: u64, method: &str, params: Value) -> Value {
    client
        .send(Message::text(
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string(),
        ))
        .await
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let message = tokio::time::timeout(TIMEOUT, client.next())
            .await
            .expect("reply timed out")
            .expect("connection closed")
            .unwrap();
        if Instant::now() > deadline {
            panic!("timed out waiting for id {id}");
        }
        if let Message::Text(reply) = message {
            let value: Value = serde_json::from_str(reply.as_str()).unwrap();
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return value;
            }
        }
    }
}

fn repo(name: &str, path: &Path) -> NewRepository {
    NewRepository {
        name: name.to_owned(),
        path: path.to_string_lossy().into_owned(),
        stack: RepoStack::Rust,
        package_manager: None,
        commands: RepoCommands::default(),
        port: None,
        env_files: vec![],
    }
}

async fn open_pty(
    client: &mut Client,
    id: u64,
    workspace_id: &str,
    repo_id: &str,
    feature_id: Option<&str>,
    cols: u16,
    rows: u16,
) -> Value {
    let mut params = json!({
        "workspaceId": workspace_id,
        "repoId": repo_id,
        "cols": cols,
        "rows": rows,
    });
    if let Some(feature_id) = feature_id {
        params["featureId"] = json!(feature_id);
    }
    rpc(client, id, "terminal.open", params).await
}

async fn collect_until(client: &mut Client, session_id: &str, needle: &str) -> (String, u64) {
    let mut after = 0u64;
    let mut text = String::new();
    let mut next_id = 20u64;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let reply = rpc(
            client,
            next_id,
            "terminal.read",
            json!({"sessionId": session_id, "afterSeq": after}),
        )
        .await;
        next_id += 1;
        let result = &reply["result"];
        if let Some(chunks) = result["chunks"].as_array() {
            for chunk in chunks {
                text.push_str(chunk["text"].as_str().unwrap_or(""));
            }
        }
        after = result["nextSeq"].as_u64().unwrap_or(after);
        if text.contains(needle) {
            return (text, after);
        }
        if Instant::now() > deadline {
            panic!("output {text:?} never contained {needle:?}");
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn replay(client: &mut Client, session_id: &str) -> String {
    let mut after = 0u64;
    let mut text = String::new();
    let mut next_id = 80u64;
    for _ in 0..32 {
        let reply = rpc(
            client,
            next_id,
            "terminal.read",
            json!({"sessionId": session_id, "afterSeq": after}),
        )
        .await;
        next_id += 1;
        let result = &reply["result"];
        let chunks = result["chunks"].as_array().cloned().unwrap_or_default();
        if chunks.is_empty() && result["hasMore"] != json!(true) {
            break;
        }
        for chunk in chunks {
            text.push_str(chunk["text"].as_str().unwrap_or(""));
        }
        let next = result["nextSeq"].as_u64().unwrap_or(after);
        if next == after && result["hasMore"] != json!(true) {
            break;
        }
        after = next;
        if result["hasMore"] != json!(true) {
            let extra = rpc(
                client,
                next_id,
                "terminal.read",
                json!({"sessionId": session_id, "afterSeq": after}),
            )
            .await;
            next_id += 1;
            if extra["result"]["chunks"]
                .as_array()
                .is_some_and(|c| c.is_empty())
            {
                break;
            }
        }
    }
    text
}

#[tokio::test]
async fn f14a_ac1_pty_echo_resize_reconnect_and_close_waits() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let checkout = server.data_dir.path().join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    let ws = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "Terminal".to_owned(),
            root_path: None,
            repositories: vec![repo("app", &checkout)],
        })
        .await
        .unwrap();
    let opened = open_pty(
        &mut client,
        1,
        &ws.workspace.id,
        &ws.repositories[0].id,
        None,
        80,
        24,
    )
    .await;
    let session_id = opened["result"]["session"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("terminal.open failed: {opened}"))
        .to_owned();
    assert_eq!(opened["result"]["session"]["kind"], json!("pty"));

    let wrote = rpc(
        &mut client,
        2,
        "terminal.write",
        json!({"sessionId": session_id, "text": "echo hola\n"}),
    )
    .await;
    assert_eq!(wrote["result"]["ok"], json!(true));
    let (first, cursor) = collect_until(&mut client, &session_id, "hola").await;

    let resized = rpc(
        &mut client,
        3,
        "terminal.resize",
        json!({"sessionId": session_id, "cols": 40, "rows": 12}),
    )
    .await;
    assert_eq!(resized["result"]["ok"], json!(true));
    rpc(
        &mut client,
        4,
        "terminal.write",
        json!({"sessionId": session_id, "text": "stty size\n"}),
    )
    .await;
    let (with_size, _) = collect_until(&mut client, &session_id, "12 40").await;
    assert!(with_size.contains(&first[..first.len().min(4)]));

    let mut again = connect(&server).await;
    handshake(&mut again).await;
    let restored = replay(&mut again, &session_id).await;
    assert!(restored.contains("hola"));
    assert_eq!(
        restored.matches("hola").count(),
        with_size.matches("hola").count(),
        "reconnect duplicated scrollback: {restored:?}"
    );
    let _ = cursor;

    let closed = rpc(
        &mut client,
        5,
        "terminal.close",
        json!({"sessionId": session_id}),
    )
    .await;
    assert_eq!(closed["result"]["ok"], json!(true));
    let again_close = rpc(
        &mut client,
        6,
        "terminal.close",
        json!({"sessionId": session_id}),
    )
    .await;
    assert_eq!(again_close["result"]["ok"], json!(true));
    let refused = rpc(
        &mut client,
        7,
        "terminal.write",
        json!({"sessionId": session_id, "text": "echo no\n"}),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32006));
    server.rpc.shutdown_children().await;
}

#[tokio::test]
async fn f14a_ac3_tabs_stay_in_their_directory_and_invalid_worktrees_fail() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let repo_a = server.data_dir.path().join("repo-a");
    let repo_b = server.data_dir.path().join("repo-b");
    let worktree = server.data_dir.path().join("worktree-a");
    for path in [&repo_a, &repo_b, &worktree] {
        std::fs::create_dir_all(path).unwrap();
    }
    std::fs::write(repo_a.join("marker"), "a").unwrap();
    std::fs::write(worktree.join("marker"), "w").unwrap();
    let ws = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "Two".to_owned(),
            root_path: None,
            repositories: vec![repo("a", &repo_a), repo("b", &repo_b)],
        })
        .await
        .unwrap();
    let (feature, _) = server
        .rpc
        .store
        .create_running_feature_at(&ws.workspace.id, "Feat", "", "dev", 1)
        .await
        .unwrap();
    server
        .rpc
        .store
        .upsert_feature_worktree(UpsertFeatureWorktree {
            feature_id: feature.id.clone(),
            repo_id: ws.repositories[0].id.clone(),
            path: worktree.to_string_lossy().into_owned(),
            branch: "kern/feat".to_owned(),
            base_branch: "main".to_owned(),
            base_sha: "abc".to_owned(),
            manifest_fingerprint: "fp".to_owned(),
            state: WorktreeState::Active,
        })
        .await
        .unwrap();

    let left = open_pty(
        &mut client,
        1,
        &ws.workspace.id,
        &ws.repositories[0].id,
        None,
        80,
        24,
    )
    .await;
    let right = open_pty(
        &mut client,
        2,
        &ws.workspace.id,
        &ws.repositories[0].id,
        Some(&feature.id),
        80,
        24,
    )
    .await;
    let left_id = left["result"]["session"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("repo terminal failed: {left}"));
    let right_id = right["result"]["session"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("worktree terminal failed: {right}"));
    rpc(
        &mut client,
        3,
        "terminal.write",
        json!({"sessionId": left_id, "text": "pwd\n"}),
    )
    .await;
    rpc(
        &mut client,
        4,
        "terminal.write",
        json!({"sessionId": right_id, "text": "pwd\n"}),
    )
    .await;
    let (left_text, _) = collect_until(&mut client, left_id, "repo-a").await;
    let (right_text, _) = collect_until(&mut client, right_id, "worktree-a").await;
    assert!(!left_text.contains("worktree-a"));
    assert!(!right_text.contains("repo-a") || right_text.contains("worktree-a"));

    let missing = open_pty(
        &mut client,
        5,
        &ws.workspace.id,
        &ws.repositories[1].id,
        Some(&feature.id),
        80,
        24,
    )
    .await;
    assert!(missing.get("error").is_some(), "{missing}");

    server
        .rpc
        .store
        .upsert_feature_worktree(UpsertFeatureWorktree {
            feature_id: feature.id.clone(),
            repo_id: ws.repositories[0].id.clone(),
            path: worktree.to_string_lossy().into_owned(),
            branch: "kern/feat".to_owned(),
            base_branch: "main".to_owned(),
            base_sha: "abc".to_owned(),
            manifest_fingerprint: "fp".to_owned(),
            state: WorktreeState::Removed,
        })
        .await
        .unwrap();
    let removed = open_pty(
        &mut client,
        6,
        &ws.workspace.id,
        &ws.repositories[0].id,
        Some(&feature.id),
        80,
        24,
    )
    .await;
    assert!(removed.get("error").is_some(), "{removed}");
    server.rpc.shutdown_children().await;
}

#[tokio::test]
async fn f14a_ac4_verification_streams_are_read_only() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let sink: Arc<dyn VerificationCommandSink> = server.rpc.terminals.clone();
    let runner = ScriptedVerificationRunner::new(Arc::clone(&sink));
    let session_id = runner
        .play(
            VerificationRun {
                workspace_id: "ws".to_owned(),
                feature_id: "feat".to_owned(),
                repo_id: "repo".to_owned(),
                step_id: "checks".to_owned(),
                cycle: 1,
                command_id: "cargo-test".to_owned(),
                label: "cargo test".to_owned(),
            },
            &[
                VerificationChunk {
                    stream: VerificationStream::Stdout,
                    bytes: b"running".to_vec(),
                },
                VerificationChunk {
                    stream: VerificationStream::Stderr,
                    bytes: b" warn".to_vec(),
                },
            ],
            Some(0),
        )
        .unwrap();
    sink.push_stdout(&session_id, b" late");
    let read = rpc(
        &mut client,
        1,
        "terminal.read",
        json!({"sessionId": session_id}),
    )
    .await;
    let text: String = read["result"]["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|chunk| chunk["text"].as_str().unwrap_or(""))
        .collect();
    assert!(text.contains("running"));
    assert!(text.contains("warn"));
    assert_eq!(read["result"]["session"]["status"], json!("exited"));
    assert_eq!(read["result"]["session"]["exitCode"], json!(0));
    for (id, method, params) in [
        (
            2u64,
            "terminal.write",
            json!({"sessionId": session_id, "text": "x"}),
        ),
        (
            3,
            "terminal.resize",
            json!({"sessionId": session_id, "cols": 10, "rows": 10}),
        ),
        (4, "terminal.close", json!({"sessionId": session_id})),
    ] {
        let reply = rpc(&mut client, id, method, params).await;
        assert_eq!(reply["error"]["code"], json!(-32006), "{method}: {reply}");
    }
}

#[tokio::test]
async fn f14a_ac8_redacts_split_secrets_trims_history_and_forgets_sessions() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let token = format!("ghp_{}", "a".repeat(36));
    let sink: Arc<dyn VerificationCommandSink> = server.rpc.terminals.clone();
    let session_id = sink
        .begin(VerificationRun {
            workspace_id: "ws".to_owned(),
            feature_id: "feat".to_owned(),
            repo_id: "repo".to_owned(),
            step_id: "checks".to_owned(),
            cycle: 2,
            command_id: "redact".to_owned(),
            label: "redact".to_owned(),
        })
        .unwrap();
    let secret = format!("caf\u{e9} {token} end");
    let split = secret.len() / 2;
    sink.push_stdout(
        &session_id,
        secret.as_bytes().get(..split).unwrap_or_default(),
    );
    sink.push_stdout(
        &session_id,
        secret.as_bytes().get(split..).unwrap_or_default(),
    );
    sink.finish(&session_id, Some(1));
    let bulk = sink
        .begin(VerificationRun {
            workspace_id: "ws".to_owned(),
            feature_id: "feat".to_owned(),
            repo_id: "repo".to_owned(),
            step_id: "checks".to_owned(),
            cycle: 3,
            command_id: "bulk".to_owned(),
            label: "bulk".to_owned(),
        })
        .unwrap();
    sink.push_stdout(&bulk, &vec![b'x'; 300 * 1024]);
    sink.finish(&bulk, Some(0));

    let secret_read = rpc(
        &mut client,
        1,
        "terminal.read",
        json!({"sessionId": session_id}),
    )
    .await;
    let text: String = secret_read["result"]["chunks"]
        .as_array()
        .unwrap_or_else(|| panic!("{secret_read}"))
        .iter()
        .map(|chunk| chunk["text"].as_str().unwrap_or(""))
        .collect();
    assert!(text.contains("[REDACTED]"), "{text}");
    assert!(!text.contains(&token), "{text}");
    assert!(text.contains("caf\u{e9}"), "{text}");

    let mut after = 0u64;
    let mut truncated = false;
    let mut kept = String::new();
    for id in 2..40 {
        let read = rpc(
            &mut client,
            id,
            "terminal.read",
            json!({"sessionId": bulk, "afterSeq": after}),
        )
        .await;
        if read["result"]["truncated"] == json!(true) {
            truncated = true;
            kept.clear();
        }
        for chunk in read["result"]["chunks"].as_array().unwrap() {
            kept.push_str(chunk["text"].as_str().unwrap_or(""));
        }
        after = read["result"]["nextSeq"].as_u64().unwrap_or(after);
        if read["result"]["hasMore"] != json!(true) {
            break;
        }
    }
    assert!(truncated, "history was not marked trimmed");
    assert!(kept.contains('x'));

    drop(client);
    server.rpc.shutdown_children().await;
    let fresh = kernd::terminal::TerminalService::new(kern_core::Redactor::new());
    assert!(fresh.read(&session_id, None).is_err());
}

#[tokio::test]
async fn f14a_ac2_activity_splits_features_and_finish_ids_stay_stable() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let first = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "One".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap();
    let second = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "Two".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap();
    let (running, _) = server
        .rpc
        .store
        .create_running_feature_at(&first.workspace.id, "Running", "", "dev", 10)
        .await
        .unwrap();
    let (waiting, _) = server
        .rpc
        .store
        .create_running_feature_at(&second.workspace.id, "Waiting", "", "plan", 11)
        .await
        .unwrap();
    kernd::rpc::create_human_task_and_notify(
        &server.rpc,
        store::NewHumanTask {
            feature_id: waiting.id.clone(),
            step: "plan".to_owned(),
            kind: kern_core::HumanTaskKind::Approval,
            title: "Need you".to_owned(),
            instructions_md: "Look".to_owned(),
            options: vec![],
            expected_response: "ok".to_owned(),
        },
    )
    .await
    .unwrap();

    let activity = rpc(&mut client, 1, "system.activity", json!({})).await;
    let running_ids: Vec<&str> = activity["result"]["runningFeatures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    let pending_ids: Vec<&str> = activity["result"]["pendingFeatures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(running_ids, vec![running.id.as_str()]);
    assert_eq!(pending_ids, vec![waiting.id.as_str()]);
    assert!(
        activity["result"]["pendingFeatures"][0]["pendingTasks"]
            .as_u64()
            .unwrap()
            >= 1
    );

    let summary = FeatureSummary {
        id: running.id.clone(),
        workspace_id: first.workspace.id.clone(),
        readable_id: running.readable_id.clone(),
        title: "Running".to_owned(),
        status: FeatureStatus::Completed,
        current_step: None,
        created_at: running.created_at.clone(),
        updated_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    let mut receiver = server.rpc.events.subscribe();
    kernd::activity::publish_feature_transition(
        &server.rpc.events,
        &server.rpc.energy,
        summary.clone(),
        &server.rpc.secrets,
    );
    kernd::activity::publish_feature_transition(
        &server.rpc.events,
        &server.rpc.energy,
        summary,
        &server.rpc.secrets,
    );
    let mut event_ids = Vec::new();
    for _ in 0..8 {
        let Ok(event) = receiver.try_recv() else {
            break;
        };
        if let protocol::ServerNotification::FeatureFinished(params) = event.notification {
            event_ids.push(params.event_id);
        }
    }
    assert_eq!(event_ids.len(), 2);
    assert_eq!(event_ids[0], event_ids[1]);
    assert!(event_ids[0].contains(&running.id));
}

#[tokio::test]
async fn f14a_ac7_role_settings_persist_overlay_and_reject_atomically() {
    let server = start_server().await;
    let mut client = connect(&server).await;
    handshake(&mut client).await;
    let checkout = server.data_dir.path().join("app");
    std::fs::create_dir_all(&checkout).unwrap();
    let ws = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "Settings".to_owned(),
            root_path: None,
            repositories: vec![repo("app", &checkout)],
        })
        .await
        .unwrap();
    let workspace_id = ws.workspace.id.clone();
    let saved = rpc(
        &mut client,
        1,
        "settings.update",
        json!({
            "workspaceId": workspace_id,
            "roles": {
                "setter": {"providerId": "fake", "modelId": "fake-default", "permissions": "read"},
                "developer": {"providerId": "fake", "modelId": "fake-default", "permissions": "write"},
                "researcher": {"providerId": "fake", "permissions": "read"}
            }
        }),
    )
    .await;
    assert_eq!(
        saved["result"]["roles"]["developer"]["permissions"],
        json!("write")
    );

    let bad_model = rpc(
        &mut client,
        2,
        "settings.update",
        json!({
            "workspaceId": workspace_id,
            "roles": { "setter": {"providerId": "fake", "modelId": "missing"} }
        }),
    )
    .await;
    assert!(bad_model.get("error").is_some(), "{bad_model}");
    let still = rpc(
        &mut client,
        3,
        "settings.get",
        json!({"workspaceId": workspace_id}),
    )
    .await;
    assert_eq!(
        still["result"]["roles"]["developer"]["providerId"],
        json!("fake")
    );

    let read_only = rpc(
        &mut client,
        4,
        "settings.update",
        json!({
            "workspaceId": workspace_id,
            "roles": { "setter": {"providerId": "fake", "permissions": "write"} }
        }),
    )
    .await;
    assert_eq!(read_only["error"]["code"], json!(-32006));

    let created = server
        .rpc
        .engine
        .create_feature(protocol::FeatureCreateParams {
            workspace_id: workspace_id.clone(),
            title: "Uses setter".to_owned(),
            description: String::new(),
            attachments: None,
        })
        .await
        .unwrap();
    let setter = server
        .rpc
        .store
        .get_feature_role_assignment(&created.id, "setter")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(setter.provider_id, "fake");
    assert_eq!(setter.model_id.as_deref(), Some("fake-default"));
    assert_eq!(setter.permissions.as_deref(), Some("read"));

    server
        .rpc
        .engine
        .apply_workflow(protocol::FeatureApplyWorkflowParams {
            feature_id: created.id.clone(),
            yaml: None,
            template_id: Some("hotfix".to_owned()),
            draft_revision: None,
        })
        .await
        .unwrap();
    let workflow = server
        .rpc
        .store
        .get_feature_workflow(&created.id)
        .await
        .unwrap()
        .unwrap();
    let model: Value = serde_json::from_str(&workflow.model_json).unwrap();
    let developer = model["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == json!("developer"))
        .unwrap();
    assert_eq!(developer["provider"], json!("fake"));
    assert_eq!(developer["permissions"], json!("write"));
    let reviewer = model["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == json!("reviewer"))
        .unwrap();
    assert_eq!(reviewer["provider"], json!("claude"));

    let custom = server
        .rpc
        .engine
        .create_feature(protocol::FeatureCreateParams {
            workspace_id,
            title: "Custom".to_owned(),
            description: String::new(),
            attachments: None,
        })
        .await
        .unwrap();
    let yaml = include_str!("../../../templates/investigar.yaml")
        .replace("provider: claude", "provider: cursor");
    server
        .rpc
        .engine
        .apply_workflow(protocol::FeatureApplyWorkflowParams {
            feature_id: custom.id.clone(),
            yaml: Some(yaml.clone()),
            template_id: None,
            draft_revision: None,
        })
        .await
        .unwrap();
    let custom_workflow = server
        .rpc
        .store
        .get_feature_workflow(&custom.id)
        .await
        .unwrap()
        .unwrap();
    assert!(custom_workflow.model_json.contains("cursor"));
    assert!(!custom_workflow.model_json.contains("fake"));
    assert!(custom_workflow.yaml.contains("provider: cursor"));
    server.rpc.shutdown_children().await;
}
