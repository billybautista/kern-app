#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::{Sink, SinkExt, Stream, StreamExt};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;
use store::SUPPORTED_SCHEMA_VERSION;
use tokio_tungstenite::tungstenite::Message;

const BIN: &str = env!("CARGO_BIN_EXE_kernd");
const TOKEN: &str = "f14b-restart-token";
const TIMEOUT: Duration = Duration::from_secs(20);

fn migration_version(path: &Path) -> i64 {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap();
    name.split('_').next().unwrap().parse().unwrap()
}

async fn seed_previous_schema(db_path: &Path) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../store/migrations");
    let partial_dir = tempfile::tempdir().unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&source)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("sql"))
        .collect();
    files.sort();
    let skipped_version = migration_version(&files.pop().unwrap());

    for file in &files {
        std::fs::copy(file, partial_dir.path().join(file.file_name().unwrap())).unwrap();
    }

    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(db_path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(partial_dir.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let applied: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(applied < skipped_version);

    sqlx::query(
        "INSERT INTO workspaces (id, name, root_path, next_feature_seq, created_at, updated_at)
         VALUES ('ws-kept', 'Kept workspace', NULL, 1, '2024-01-01T00:00:00.000Z', '2024-01-01T00:00:00.000Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO features (
            id, workspace_id, readable_id, title, description, status, current_step, created_at, updated_at
         ) VALUES (
            'feat-kept', 'ws-kept', '1', 'Kept feature', 'still here', 'completed', NULL,
            '2024-01-01T00:00:00.000Z', '2024-01-01T00:00:00.000Z'
         )",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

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

fn start(data_dir: &Path) -> Running {
    let mut child = Command::new(BIN)
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--token")
        .arg(TOKEN)
        .env_remove("KERND_TOKEN")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let handle = std::thread::spawn(move || {
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        reader
    });
    let line = rx.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
        let _ = child.kill();
        panic!("kernd did not print the ready line in time");
    });
    let _stdout = handle.join().unwrap();
    let ready: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(
        ready["ready"], true,
        "new kernd must announce ready only after opening the store"
    );
    let port = u16::try_from(ready["port"].as_u64().unwrap()).unwrap();
    Running { child, port }
}

async fn call<T>(socket: &mut T, id: i64, method: &str, params: Option<Value>) -> Value
where
    T: Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let payload = match params {
        Some(params) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }),
        None => json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        }),
    };
    socket
        .send(Message::text(payload.to_string()))
        .await
        .unwrap();
    let reply = tokio::time::timeout(TIMEOUT, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Message::Text(text) = reply else {
        panic!("expected a text frame");
    };
    serde_json::from_str(text.as_str()).unwrap()
}

#[tokio::test]
async fn new_daemon_migrates_previous_schema_before_ready_and_keeps_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kern.db");
    seed_previous_schema(&db_path).await;

    let mut running = start(dir.path());
    let url = format!("ws://127.0.0.1:{}/ws?token={TOKEN}", running.port);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let handshake = call(
        &mut socket,
        0,
        "handshake",
        Some(json!({ "protocolVersion": protocol::PROTOCOL_VERSION })),
    )
    .await;
    assert!(handshake.get("result").is_some(), "{handshake}");

    let listed = call(&mut socket, 1, "workspace.list", None).await;
    let workspaces = listed["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(workspaces[0]["name"], "Kept workspace");
    assert_eq!(workspaces[0]["id"], "ws-kept");

    let features = call(
        &mut socket,
        2,
        "feature.list",
        Some(json!({ "workspaceId": "ws-kept" })),
    )
    .await;
    let rows = features["result"]["features"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["title"], "Kept feature");
    assert_eq!(rows[0]["status"], "completed");

    kill(Pid::from_raw(running.child.id() as i32), Signal::SIGTERM).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if running.child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "kernd did not exit");
        std::thread::sleep(Duration::from_millis(25));
    }

    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&db_path)
            .read_only(true),
    )
    .await
    .unwrap();
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(version, SUPPORTED_SCHEMA_VERSION);
    let title: String = sqlx::query_scalar("SELECT title FROM features WHERE id = 'feat-kept'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "Kept feature");
    pool.close().await;
}
