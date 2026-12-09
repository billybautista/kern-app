#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Live activity of a chat turn, as clients and the database see it.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{AgentProvider, FakeProvider, ProviderRegistry};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::{SecretRegistry, redact_notification};
use protocol::{PROTOCOL_VERSION, ServerNotification};
use serde_json::{Value, json};
use store::Store;
use tokio::sync::broadcast::error::TryRecvError;

const DELTAS: usize = 5_000;

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn call(conn: &mut Connection, ctx: &RpcContext, method: &str, params: Value) -> Value {
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    match conn.handle_text(&request.to_string(), ctx).await {
        Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected Reply, got {other:?}"),
    }
}

/// A turn with `DELTAS` pieces of text and a secret cut in two on each stream,
/// with an event of another kind between the halves.
fn recording(first: &str, second: &str) -> String {
    let secret = [first, second].concat();
    let mut lines = vec![
        json!({"type": "reasoning_delta", "text": format!("thinking {first}")}),
        json!({"type": "tool_started", "call_id": "cmd", "name": "shell", "input": {}}),
        json!({"type": "reasoning_delta", "text": format!("{second} done. ")}),
        json!({"type": "command_output_delta", "call_id": "cmd", "text": format!("out {first}")}),
        json!({"type": "plan_updated", "entries": [{"text": "Read", "status": "in_progress"}]}),
        json!({"type": "command_output_delta", "call_id": "cmd", "text": format!("{second} end ")}),
        json!({"type": "tool_finished", "call_id": "cmd", "name": "shell", "output": {}, "is_error": false}),
    ];
    let mut text = String::new();
    for index in 0..DELTAS {
        let piece = format!("w{index} ");
        text.push_str(&piece);
        lines.push(json!({"type": "message_delta", "text": piece}));
    }
    lines.push(json!({"type": "message_delta", "text": format!("key {first}")}));
    lines.push(json!({"type": "file_changed", "path": "a.txt", "kind": "modified"}));
    lines.push(json!({"type": "message_delta", "text": format!("{second} bye")}));
    text.push_str(&format!("key {secret} bye"));
    lines.push(json!({"type": "message", "role": "assistant", "text": text}));
    lines.push(json!({"type": "turn_completed", "session_id": "s", "final_text": text}));
    lines
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn fragments_are_live_only_and_a_split_secret_shows_up_nowhere() {
    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let events = EventBus::new();
    let secrets = SecretRegistry::new();
    let (first, second) = ("kern_live_half_one_", "half_two_993311");
    secrets.register_secret(&[first, second].concat());

    let provider: Arc<dyn AgentProvider> =
        Arc::new(FakeProvider::from_jsonl_str(recording(first, second)).with_id("fake"));
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        events.clone(),
        secrets.clone(),
        ProviderRegistry::new(vec![provider]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = Connection::default();
    call(
        &mut conn,
        &ctx,
        "handshake",
        json!({"protocolVersion": PROTOCOL_VERSION}),
    )
    .await;
    let chat = call(
        &mut conn,
        &ctx,
        "chat.create",
        json!({"provider": "fake", "permission": "read_only"}),
    )
    .await;
    let chat_id = chat["result"]["id"].as_str().unwrap().to_owned();

    let mut bus = events.subscribe();
    let sent = call(
        &mut conn,
        &ctx,
        "chat.send",
        json!({"chatId": chat_id, "text": "go"}),
    )
    .await;
    let turn_id = sent["result"]["turnId"].as_str().unwrap().to_owned();

    let mut wire = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match bus.try_recv() {
            Ok(published) => {
                let notification = redact_notification(published.notification, &secrets);
                let done = matches!(&notification, ServerNotification::ChatUpdated(update)
                    if update.chat.status == protocol::ChatStatus::Idle);
                wire.push(serde_json::to_value(&notification).unwrap());
                if done {
                    break;
                }
            }
            Err(TryRecvError::Empty) => {
                assert!(tokio::time::Instant::now() < deadline, "no end of turn");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Err(err) => panic!("the bus lost events: {err}"),
        }
    }

    let of_type = |kind: &str| -> Vec<&Value> {
        wire.iter()
            .filter(|n| n["method"] == "chat.event" && n["params"]["event"]["type"] == kind)
            .collect()
    };
    let streamed = |kind: &str| -> String {
        of_type(kind)
            .iter()
            .map(|n| n["params"]["event"]["text"].as_str().unwrap())
            .collect()
    };
    assert!(of_type("message_delta").len() >= DELTAS);
    for kind in ["message_delta", "reasoning_delta", "command_output_delta"] {
        assert!(
            of_type(kind)
                .iter()
                .all(|n| n["params"]["seq"].is_null() && n["params"]["turnId"] == turn_id),
            "{kind} is live only"
        );
        let text = streamed(kind);
        assert!(text.contains("[REDACTED]"), "{kind}: {text:.200}");
        assert!(!text.contains(first) && !text.contains(second), "{kind}");
    }
    let activity: Vec<&Value> = wire
        .iter()
        .filter(|n| n["method"] == "turn.activity")
        .collect();
    assert_eq!(activity.first().unwrap()["params"]["state"], "running");
    assert_eq!(activity.last().unwrap()["params"]["state"], "finished");
    assert!(
        activity
            .iter()
            .all(|n| n["params"]["turnId"] == turn_id && n["params"]["chatId"] == chat_id)
    );

    let rows = store.list_chat_events(&chat_id).await.unwrap();
    let count = |kind: &str| rows.iter().filter(|row| row.kind == kind).count();
    for kind in ["message_delta", "reasoning_delta", "command_output_delta"] {
        assert_eq!(count(kind), 0, "{kind} must not be stored");
    }
    for kind in [
        "message",
        "reasoning",
        "plan_updated",
        "tool_started",
        "tool_finished",
        "file_changed",
        "turn_completed",
    ] {
        assert_eq!(count(kind), 1, "{kind}");
    }
    assert!(rows.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1));
    let page = store
        .list_chat_messages_page(&chat_id, None, 50)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 2, "the question and one reply");

    let mut everything = serde_json::to_string(&wire).unwrap();
    everything.extend(rows.iter().map(|row| row.payload_json.as_str()));
    everything.extend(page.messages.iter().map(|message| message.text.as_str()));
    everything.push_str(&String::from_utf8_lossy(&logs.0.lock().unwrap()));
    assert!(!everything.contains(first));
    assert!(!everything.contains(second));
}

#[tokio::test]
async fn the_idle_timeout_of_a_workspace_is_read_and_changed_over_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = Connection::default();
    call(
        &mut conn,
        &ctx,
        "handshake",
        json!({"protocolVersion": PROTOCOL_VERSION}),
    )
    .await;
    let created = call(&mut conn, &ctx, "workspace.create", json!({"name": "W"})).await;
    let id = created["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["result"]["agentIdleTimeoutSeconds"], 600);

    let changed = call(
        &mut conn,
        &ctx,
        "workspace.update",
        json!({"id": id, "agentIdleTimeoutSeconds": 900}),
    )
    .await;
    assert_eq!(changed["result"]["agentIdleTimeoutSeconds"], 900);

    let rejected = call(
        &mut conn,
        &ctx,
        "workspace.update",
        json!({"id": id, "agentIdleTimeoutSeconds": 120}),
    )
    .await;
    assert_eq!(
        rejected["error"]["code"],
        json!(protocol::ErrorCode::InvalidParams.code())
    );
    let read = call(&mut conn, &ctx, "workspace.get", json!({"id": id})).await;
    assert_eq!(read["result"]["agentIdleTimeoutSeconds"], 900);
}
