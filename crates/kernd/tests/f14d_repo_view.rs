//! WebSocket coverage for F-14d: `git.diff`, `files.tree` and `files.read`.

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
use protocol::PROTOCOL_VERSION;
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

const TOKEN: &str = "f14d-token";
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

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

struct Fixture {
    server: TestServer,
    workspace_id: String,
    repo_id: String,
    feature_id: String,
}

async fn fixture() -> Fixture {
    let server = start_server().await;
    let root = server.data_dir.path().join("wt");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("keep.txt"), "one\ntwo\n").unwrap();
    std::fs::write(root.join("gone.txt"), "bye\n").unwrap();
    std::fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "base"]);
    let base = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()
        .unwrap();
    let base_sha = String::from_utf8(base.stdout).unwrap().trim().to_owned();
    let ws = server
        .rpc
        .store
        .create_workspace(NewWorkspace {
            name: "Diff".to_owned(),
            root_path: None,
            repositories: vec![repo("a", &root)],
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
            path: root.to_string_lossy().into_owned(),
            branch: "kern/feat".to_owned(),
            base_branch: "main".to_owned(),
            base_sha,
            manifest_fingerprint: "fp".to_owned(),
            state: WorktreeState::Active,
        })
        .await
        .unwrap();
    // Work done after the base commit: an edit, a deletion, a new file, an
    // ignored file and a secret.
    std::fs::write(root.join("keep.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    std::fs::write(root.join("new.txt"), "fresh\n").unwrap();
    std::fs::write(root.join("ignored.log"), "noise").unwrap();
    std::fs::write(root.join(".env"), "TOKEN=abc").unwrap();
    Fixture {
        workspace_id: ws.workspace.id,
        repo_id: ws.repositories[0].id.clone(),
        feature_id: feature.id,
        server,
    }
}

fn diff_params(f: &Fixture, source: &str) -> Value {
    json!({
        "workspaceId": f.workspace_id,
        "repoId": f.repo_id,
        "featureId": f.feature_id,
        "source": source,
    })
}

#[tokio::test]
async fn diff_lists_the_feature_changes_with_both_sides_and_hides_secrets() {
    let f = fixture().await;
    let mut client = connect(&f.server).await;
    handshake(&mut client).await;

    let reply = rpc(&mut client, 1, "git.diff", diff_params(&f, "feature")).await;
    let files = reply["result"]["files"].as_array().unwrap();
    let by_path = |path: &str| files.iter().find(|file| file["path"] == path);
    let keep = by_path("keep.txt").expect("edited file");
    assert_eq!(keep["status"], "modified");
    assert_eq!(keep["original"], "one\ntwo\n");
    assert_eq!(keep["modified"], "one\ntwo\nthree\n");
    assert_eq!(keep["additions"], 1);
    assert_eq!(by_path("gone.txt").unwrap()["status"], "deleted");
    assert_eq!(by_path("gone.txt").unwrap()["original"], "bye\n");
    assert_eq!(by_path("new.txt").unwrap()["modified"], "fresh\n");
    assert!(by_path(".env").is_none(), "secrets never appear in a diff");
    assert!(by_path("ignored.log").is_none());

    let version = reply["result"]["version"].as_str().unwrap().to_owned();
    let mut again = diff_params(&f, "feature");
    again["knownVersion"] = json!(version);
    let same = rpc(&mut client, 2, "git.diff", again.clone()).await;
    assert_eq!(same["result"]["unchanged"], true);
    assert_eq!(same["result"]["files"].as_array().unwrap().len(), 0);

    let root = f.server.data_dir.path().join("wt");
    std::fs::write(root.join("new.txt"), "fresher\n").unwrap();
    let changed = rpc(&mut client, 3, "git.diff", again).await;
    assert_eq!(changed["result"]["unchanged"], false);
}

#[tokio::test]
async fn uncommitted_diff_is_measured_against_head() {
    let f = fixture().await;
    let root = f.server.data_dir.path().join("wt");
    git(&root, &["add", "."]);
    git(&root, &["reset", "-q", ".env"]);
    git(&root, &["commit", "-q", "-m", "step"]);
    std::fs::write(root.join("keep.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    let mut client = connect(&f.server).await;
    handshake(&mut client).await;

    let uncommitted = rpc(&mut client, 1, "git.diff", diff_params(&f, "uncommitted")).await;
    let paths: Vec<_> = uncommitted["result"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(paths, vec!["keep.txt".to_owned()]);
    let feature = rpc(&mut client, 2, "git.diff", diff_params(&f, "feature")).await;
    assert!(feature["result"]["files"].as_array().unwrap().len() > 1);
}

#[tokio::test]
async fn tree_skips_ignored_files_and_read_refuses_what_it_should() {
    let f = fixture().await;
    let mut client = connect(&f.server).await;
    handshake(&mut client).await;
    let scope = json!({
        "workspaceId": f.workspace_id,
        "repoId": f.repo_id,
        "featureId": f.feature_id,
    });

    let tree = rpc(&mut client, 1, "files.tree", scope.clone()).await;
    let paths: Vec<&str> = tree["result"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(paths.contains(&"keep.txt") && paths.contains(&"new.txt"));
    assert!(!paths.contains(&"ignored.log") && !paths.contains(&"gone.txt"));

    let read = |path: &str| {
        let mut params = scope.clone();
        params["path"] = json!(path);
        params
    };
    let text = rpc(&mut client, 2, "files.read", read("keep.txt")).await;
    assert_eq!(text["result"]["kind"], "text");
    assert_eq!(text["result"]["content"], "one\ntwo\nthree\n");
    let climb = rpc(&mut client, 3, "files.read", read("../outside")).await;
    assert!(climb["error"].is_object());
    let secret = rpc(&mut client, 4, "files.read", read(".env")).await;
    assert!(secret["error"].is_object());
    assert!(!secret.to_string().contains("abc"));
    let missing = rpc(&mut client, 5, "files.read", read("nope.txt")).await;
    assert!(missing["error"].is_object());
}

#[tokio::test]
async fn without_a_feature_the_diff_is_the_uncommitted_changes_of_the_checkout() {
    let f = fixture().await;
    let mut client = connect(&f.server).await;
    handshake(&mut client).await;
    // Whatever source is asked, a checkout can only show what is not committed.
    let reply = rpc(
        &mut client,
        1,
        "git.diff",
        json!({
            "workspaceId": f.workspace_id,
            "repoId": f.repo_id,
            "source": "feature",
        }),
    )
    .await;
    assert_eq!(reply["result"]["source"], "uncommitted");
    let files = reply["result"]["files"].as_array().unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert!(paths.contains(&"keep.txt") && paths.contains(&"new.txt"));
    assert!(!paths.contains(&".env"));
}
