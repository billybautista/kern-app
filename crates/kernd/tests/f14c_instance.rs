//! F-14c: one `kernd` per data dir, its endpoint file, idle exit and the
//! diagnostics export, all with the real `kernd` binary on temp dirs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::{Sink, SinkExt, Stream, StreamExt};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use protocol::{ENDPOINT_FILE_NAME, EXIT_ALREADY_RUNNING, EndpointFile};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio_tungstenite::tungstenite::Message;

const BIN: &str = env!("CARGO_BIN_EXE_kernd");
const TOKEN: &str = "f14c-instance-token-5d1e";
const TIMEOUT: Duration = Duration::from_secs(30);

struct Running {
    child: Child,
    port: u16,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn command(data_dir: &Path, extra: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.arg("--data-dir")
        .arg(data_dir)
        .arg("--worktrees-dir")
        .arg(data_dir.join("worktrees"))
        .arg("--token")
        .arg(TOKEN)
        .args(extra)
        .env_remove("KERND_TOKEN")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

fn start(data_dir: &Path, extra: &[&str]) -> Running {
    let mut child = command(data_dir, extra).spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut reader = BufReader::new(stdout);
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        let mut rest = String::new();
        while reader.read_line(&mut rest).is_ok_and(|n| n > 0) {
            rest.clear();
        }
    });
    let line = rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
        let _ = child.kill();
        panic!("kernd did not print the ready line in time");
    });
    let ready: Value = serde_json::from_str(line.trim()).unwrap();
    let port = u16::try_from(ready["port"].as_u64().unwrap()).unwrap();
    Running { child, port }
}

fn wait_exit(child: &mut Child, within: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn read_endpoint(data_dir: &Path) -> EndpointFile {
    serde_json::from_slice(&std::fs::read(data_dir.join(ENDPOINT_FILE_NAME)).unwrap()).unwrap()
}

fn snapshot(data_dir: &Path) -> Vec<(String, u64)> {
    let mut entries: Vec<(String, u64)> = walkdir::WalkDir::new(data_dir)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            (
                entry
                    .path()
                    .strip_prefix(data_dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                entry.metadata().unwrap().len(),
            )
        })
        // The WAL grows while the first kernd works; the files a second kernd
        // could create or replace are the ones that matter.
        .filter(|(name, _)| !name.starts_with("kern.db") && !name.starts_with("logs/"))
        .collect();
    entries.sort();
    entries
}

type Socket = Box<dyn SocketLike>;

trait SocketLike:
    Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
    + Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
    + Unpin
    + Send
{
}

impl<T> SocketLike for T where
    T: Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin
        + Send
{
}

async fn call(socket: &mut Socket, id: i64, method: &str, params: Value) -> Value {
    let payload = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    socket
        .send(Message::text(payload.to_string()))
        .await
        .unwrap();
    loop {
        let reply = tokio::time::timeout(TIMEOUT, socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = reply else {
            continue;
        };
        let value: Value = serde_json::from_str(text.as_str()).unwrap();
        if value["id"] == json!(id) {
            return value;
        }
    }
}

async fn connect(port: u16) -> Socket {
    let url = format!("ws://127.0.0.1:{port}/ws?token={TOKEN}");
    let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut socket: Socket = Box::new(socket);
    let handshake = call(
        &mut socket,
        0,
        "handshake",
        json!({"protocolVersion": protocol::PROTOCOL_VERSION}),
    )
    .await;
    assert!(handshake.get("result").is_some(), "{handshake}");
    socket
}

#[test]
fn a_second_kernd_on_the_same_data_dir_exits_with_its_code_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let first = start(dir.path(), &[]);
    let before = snapshot(dir.path());
    let endpoint_before = std::fs::read(dir.path().join(ENDPOINT_FILE_NAME)).unwrap();

    let output = command(dir.path(), &["--port", "0"])
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(EXIT_ALREADY_RUNNING)));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let answer: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(answer["alreadyRunning"], json!(true));
    assert!(!stdout.contains(TOKEN));
    assert!(!stdout.contains("token"));

    assert_eq!(snapshot(dir.path()), before);
    assert_eq!(
        std::fs::read(dir.path().join(ENDPOINT_FILE_NAME)).unwrap(),
        endpoint_before
    );
    assert_eq!(read_endpoint(dir.path()).port, first.port);
}

#[test]
fn after_sigkill_of_the_first_a_new_kernd_starts_and_replaces_the_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = start(dir.path(), &[]);
    let first_pid = first.child.id();
    first.child.kill().unwrap();
    first.child.wait().unwrap();
    assert!(
        dir.path().join(ENDPOINT_FILE_NAME).exists(),
        "a killed kernd leaves its endpoint file behind"
    );
    assert_eq!(read_endpoint(dir.path()).pid, first_pid);

    let second = start(dir.path(), &[]);
    let endpoint = read_endpoint(dir.path());
    assert_eq!(endpoint.pid, second.child.id());
    assert_eq!(endpoint.port, second.port);
}

#[test]
fn endpoint_file_is_private_complete_and_removed_on_clean_exit() {
    let dir = tempfile::tempdir().unwrap();
    let mut running = start(dir.path(), &[]);
    let path = dir.path().join(ENDPOINT_FILE_NAME);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let endpoint = read_endpoint(dir.path());
    assert_eq!(endpoint.port, running.port);
    assert_eq!(endpoint.token, TOKEN);
    assert_eq!(endpoint.pid, running.child.id());
    assert_eq!(endpoint.version, env!("CARGO_PKG_VERSION"));

    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGTERM).unwrap();
    let status = wait_exit(&mut running.child, TIMEOUT).expect("kernd exits on SIGTERM");
    assert!(status.success());
    assert!(!path.exists());
}

#[test]
fn the_token_never_reaches_the_logs() {
    let dir = tempfile::tempdir().unwrap();
    let mut running = start(dir.path(), &[]);
    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGTERM).unwrap();
    wait_exit(&mut running.child, TIMEOUT).unwrap();
    for entry in walkdir::WalkDir::new(dir.path().join("logs")) {
        let entry = entry.unwrap();
        if entry.file_type().is_file() {
            let content = std::fs::read_to_string(entry.path()).unwrap();
            assert!(!content.contains(TOKEN));
        }
    }
}

#[tokio::test]
async fn idle_kernd_exits_and_a_connected_client_keeps_it_alive() {
    let dir = tempfile::tempdir().unwrap();
    let mut running = start(
        dir.path(),
        &["--exit-when-idle", "--idle-timeout-secs", "1"],
    );
    let socket = connect(running.port).await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(
        running.child.try_wait().unwrap().is_none(),
        "a connected client must keep kernd alive"
    );
    drop(socket);
    let status = wait_exit(&mut running.child, TIMEOUT).expect("idle kernd exits by itself");
    assert!(status.success());
    assert!(!dir.path().join(ENDPOINT_FILE_NAME).exists());
}

#[tokio::test]
async fn without_the_flag_kernd_stays_up_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let mut running = start(dir.path(), &["--idle-timeout-secs", "1"]);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(running.child.try_wait().unwrap().is_none());
}

fn unique(label: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{label}-{nanos:x}-{}", std::process::id())
}

#[tokio::test]
async fn diagnostics_export_contains_no_secret_nor_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let repo: PathBuf = dir.path().join("secret-named-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    store
        .create_workspace(NewWorkspace {
            name: "Diagnostics".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![".env".to_owned()],
            }],
        })
        .await
        .unwrap();
    store.close().await;

    let running = start(dir.path(), &[]);

    // Secrets that did not exist when kernd started, in a `.env` and in the logs.
    let from_env = unique("env-secret-value");
    let from_env_quoted = unique("quoted-secret-value");
    std::fs::write(
        repo.join(".env"),
        format!("DATABASE_PASSWORD={from_env}\nAPI_KEY=\"{from_env_quoted}\"\n"),
    )
    .unwrap();
    let logs = dir.path().join("logs");
    std::fs::write(
        logs.join("kernd.log.2000-01-01"),
        format!(
            "old line one\nconnecting with {from_env} and {from_env_quoted}\nrepo at {}\nbearer {TOKEN}\n",
            repo.display()
        ),
    )
    .unwrap();

    let mut socket = connect(running.port).await;
    let report = call(&mut socket, 1, "diagnostics.get", json!({})).await;
    let result = &report["result"];
    assert_eq!(result["kerndVersion"], json!(env!("CARGO_PKG_VERSION")));
    assert!(result["schemaVersion"].as_u64().unwrap() > 0);
    assert!(
        result["worktreesDir"]
            .as_str()
            .unwrap()
            .ends_with("worktrees")
    );
    let report_text = report.to_string();
    assert!(
        !report_text.contains("Diagnostics"),
        "workspace names stay out"
    );
    assert!(!report_text.contains("secret-named-repo"));

    let export = call(
        &mut socket,
        2,
        "diagnostics.export",
        json!({"appVersion": "9.9.9"}),
    )
    .await;
    let path = PathBuf::from(export["result"]["path"].as_str().unwrap());
    assert!(path.starts_with(dir.path().join("diagnostics")));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("kernd version"));
    assert!(content.contains("9.9.9"));
    assert!(content.contains("old line one"), "log tail is included");
    for secret in [from_env.as_str(), from_env_quoted.as_str(), TOKEN] {
        assert!(!content.contains(secret), "export leaked {secret}");
    }
    assert!(!content.contains("secret-named-repo"));
}
