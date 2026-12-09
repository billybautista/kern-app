#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kernd::VERSION;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_kernd");
const TIMEOUT: Duration = Duration::from_secs(15);

fn command(data_dir: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.arg("--data-dir")
        .arg(data_dir)
        .env_remove("KERND_TOKEN")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

struct Running {
    child: Child,
    port: u16,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(mut cmd: Command) -> Running {
    let mut child = cmd.spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    // Read the first line on a helper thread so a hung child cannot block the test.
    let handle = std::thread::spawn(move || {
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        reader
    });
    let line = match rx.recv_timeout(TIMEOUT) {
        Ok(line) => line,
        Err(_) => {
            let _ = child.kill();
            panic!("kernd did not print the ready line in time");
        }
    };
    let stdout = handle.join().unwrap();
    let ready: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(ready["ready"], Value::Bool(true));
    assert_eq!(ready["version"], Value::String(VERSION.to_owned()));
    let port = u16::try_from(ready["port"].as_u64().unwrap()).unwrap();
    assert!(port > 0);
    Running {
        child,
        port,
        stdout,
    }
}

fn wait_exit(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "kernd did not exit in time");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn version_flag_prints_version_and_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    let output = command(dir.path()).arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("kernd {VERSION}\n")
    );
}

#[test]
fn missing_token_fails_with_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let output = command(dir.path()).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("KERND_TOKEN")
    );
}

#[test]
fn blank_env_token_fails() {
    let dir = tempfile::tempdir().unwrap();
    let output = command(dir.path()).env("KERND_TOKEN", "").output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn env_token_starts_the_daemon_with_a_ready_line() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(dir.path());
    cmd.env("KERND_TOKEN", "env-token");
    let running = start(cmd);
    assert!(running.port > 0);
}

fn shutdown_exits_zero(signal: Signal) {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(dir.path());
    cmd.args(["--token", "t"]);
    let mut running = start(cmd);
    kill(Pid::from_raw(running.child.id() as i32), signal).unwrap();
    let status = wait_exit(&mut running.child);
    assert!(status.success(), "{status:?}");
}

#[test]
fn sigterm_exits_zero() {
    shutdown_exits_zero(Signal::SIGTERM);
}

#[test]
fn sigint_exits_zero() {
    shutdown_exits_zero(Signal::SIGINT);
}

#[test]
fn token_never_reaches_stdout_or_log_files() {
    let dir = tempfile::tempdir().unwrap();
    let token = "distinctive-token-9f3a1c7e";
    let mut cmd = command(dir.path());
    cmd.args(["--token", token]).env("RUST_LOG", "debug");
    let mut running = start(cmd);
    // Read while it runs: debug logging fills the pipe and would block kernd.
    let mut piped = running.child.stderr.take().unwrap();
    let draining = std::thread::spawn(move || {
        let mut text = String::new();
        piped.read_to_string(&mut text).unwrap();
        text
    });

    // Touch the server with the token in the query string and with a bad one.
    let port = running.port;
    http_get(port, &format!("/ws?token={token}"));
    http_get(port, "/ws?token=wrong");
    http_get(port, "/health");

    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(wait_exit(&mut running.child).success());

    let mut rest = String::new();
    running.stdout.read_to_string(&mut rest).unwrap();
    assert!(!rest.contains(token));

    assert!(!draining.join().unwrap().contains(token));

    let mut log_files = 0;
    for entry in std::fs::read_dir(dir.path().join("logs")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with("kernd.log") {
            log_files += 1;
            let content = std::fs::read_to_string(entry.path()).unwrap();
            assert!(!content.contains(token));
        }
    }
    assert!(log_files >= 1, "no kernd.log* file was written");
}

fn http_get(port: u16, path: &str) {
    use std::io::Write;
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
}

#[tokio::test]
async fn future_schema_database_prevents_kernd_startup_without_modifying_file() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");

    let store = store::Store::open(&db_path).await.unwrap();
    sqlx::query("PRAGMA user_version = 99")
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(store.pool())
        .await
        .unwrap();
    store.close().await;

    let wal_path = dir.path().join("kern.db-wal");
    let shm_path = dir.path().join("kern.db-shm");
    let _ = std::fs::remove_file(&wal_path);
    let _ = std::fs::remove_file(&shm_path);

    let before_bytes = std::fs::read(&db_path).unwrap();

    let output = command(dir.path()).args(["--token", "t"]).output().unwrap();
    assert!(!output.status.success(), "kernd must refuse future schema");
    assert!(
        output.stdout.is_empty(),
        "kernd must not print ready line; got stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("99") && stderr.contains("schema version"),
        "expected clear schema version error in stderr, got: {stderr}"
    );

    let after_bytes = std::fs::read(&db_path).unwrap();
    assert_eq!(before_bytes, after_bytes, "kern.db bytes changed");
    assert!(!wal_path.exists(), "-wal file was created");
    assert!(!shm_path.exists(), "-shm file was created");
}

#[tokio::test]
async fn startup_recovery_converts_orphaned_active_interval_before_ready() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");

    // Seed an orphaned running feature whose active interval stopped heartbeating before restart.
    let store = store::Store::open(&db_path).await.unwrap();
    let ws = store
        .create_workspace(store::NewWorkspace {
            name: "Crash WS".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap()
        .workspace;
    let t_start = 1_700_000_000_000_i64;
    let t_last_hb = t_start + 15_000;
    let (feature, _) = store
        .create_running_feature_at(&ws.id, "Crashed Feature", "", "implement", t_start)
        .await
        .unwrap();
    store.touch_active_heartbeats(t_last_hb).await.unwrap();
    store.close().await;

    // Launch the real kernd binary and stop it as soon as it prints `ready`.
    let mut cmd = command(dir.path());
    cmd.args(["--token", "recovery-test-token"]);
    let mut running = start(cmd);
    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(wait_exit(&mut running.child).success());

    // Re-open SQLite and verify the orphaned active interval was converted to interrupted.
    let store = store::Store::open(&db_path).await.unwrap();
    let stored = store.get_feature(&feature.id).await.unwrap();
    assert_eq!(stored.status, "interrupted");

    let intervals = store.list_time_intervals(&feature.id).await.unwrap();
    assert_eq!(intervals.len(), 2);
    let expected_hb = kern_core::format_rfc3339_ms(t_last_hb).unwrap();
    assert_eq!(intervals[0].kind, store::IntervalKind::Active);
    assert_eq!(intervals[0].ended_at.as_deref(), Some(expected_hb.as_str()));
    assert_eq!(intervals[1].kind, store::IntervalKind::Interrupted);
    assert_eq!(intervals[1].started_at, expected_hb);
    assert!(intervals[1].ended_at.is_none());
}
