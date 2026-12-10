#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestKind,
    AgentRequestResponse, AuthState, BoxFuture, MessageRole, ProviderCapabilities, ProviderModel,
    ProviderRegistry, ProviderStatus, RedactedEventSender, SessionHandle, SessionId,
    SessionRequest, TurnInput, TurnStream,
};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::{SecretRegistry, redact_notification};
use protocol::{AgentEventInfo, ErrorCode, PROTOCOL_VERSION, ServerNotification, Topic};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};
use tokio::sync::Notify;
use ulid::Ulid;

fn init_temp_repo(dir: &Path, name: &str) -> PathBuf {
    let repo = dir.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "Chat Test"]);
    run(&["config", "user.email", "chat@kern.local"]);
    std::fs::write(repo.join("README.md"), "# repo\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);
    repo
}

enum ScriptedTurn {
    /// Emits deltas, sends a permission request, waits for `respond_to_request`,
    /// then emits final message (containing optional secret) and TurnCompleted.
    PermissionThenReply {
        request_id: String,
        deltas: Vec<String>,
        reply_text: String,
    },
    /// Emits one delta, then pauses until `release` or `interrupt_turn` is called.
    HoldUntilReleasedOrInterrupted {
        release: Arc<Notify>,
        reply_text: String,
    },
    /// Immediately emits a final message and TurnCompleted echoing the prompt prefix.
    QuickReply { reply_text: String },
}

struct ControlledProviderInner {
    id: String,
    capabilities: ProviderCapabilities,
    turns: Mutex<std::collections::VecDeque<ScriptedTurn>>,
    prompts: Mutex<Vec<String>>,
    opened: Mutex<Vec<SessionRequest>>,
    steer_calls: AtomicUsize,
    interrupt_calls: AtomicUsize,
    responses: Mutex<Vec<AgentRequestResponse>>,
    permission_notifiers: Mutex<HashMap<String, Arc<Notify>>>,
    interrupt_notifiers: Mutex<HashMap<String, Arc<Notify>>>,
    session_redactors: Mutex<HashMap<String, kern_core::Redactor>>,
}

#[derive(Clone)]
struct ControlledProvider {
    inner: Arc<ControlledProviderInner>,
}

impl ControlledProvider {
    fn new(id: &str, steer: bool, turns: Vec<ScriptedTurn>) -> Self {
        Self {
            inner: Arc::new(ControlledProviderInner {
                id: id.to_owned(),
                capabilities: ProviderCapabilities {
                    live_session: true,
                    resume: true,
                    structured_output: true,
                    steer,
                    interrupt: true,
                    interactive_permissions: true,
                    token_usage: false,
                    cost: false,
                },
                turns: Mutex::new(turns.into()),
                prompts: Mutex::new(Vec::new()),
                opened: Mutex::new(Vec::new()),
                steer_calls: AtomicUsize::new(0),
                interrupt_calls: AtomicUsize::new(0),
                responses: Mutex::new(Vec::new()),
                permission_notifiers: Mutex::new(HashMap::new()),
                interrupt_notifiers: Mutex::new(HashMap::new()),
                session_redactors: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.inner.prompts.lock().unwrap().clone()
    }

    fn steer_calls(&self) -> usize {
        self.inner.steer_calls.load(Ordering::SeqCst)
    }

    fn interrupt_calls(&self) -> usize {
        self.inner.interrupt_calls.load(Ordering::SeqCst)
    }

    fn responses(&self) -> Vec<AgentRequestResponse> {
        self.inner.responses.lock().unwrap().clone()
    }
}

impl AgentProvider for ControlledProvider {
    fn id(&self) -> &str {
        &self.inner.id
    }
    fn display_name(&self) -> &str {
        "Controlled Chat Fake"
    }
    fn models(&self) -> Vec<ProviderModel> {
        vec![ProviderModel {
            id: "fake-chat".to_owned(),
            name: "Fake Chat".to_owned(),
            is_default: true,
            efforts: Vec::new(),
        }]
    }
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        Box::pin(async {
            Ok(ProviderStatus {
                installed: true,
                version: Some("1.0.0".to_owned()),
                authenticated: AuthState::Authenticated,
                binary_path: None,
                status_note: None,
            })
        })
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities
    }
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let id = format!("sess-{}", Ulid::generate());
            inner.opened.lock().unwrap().push(request.clone());
            inner
                .session_redactors
                .lock()
                .unwrap()
                .insert(id.clone(), request.redactor);
            Ok(SessionHandle {
                id,
                provider: inner.id.clone(),
            })
        })
    }
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            inner
                .session_redactors
                .lock()
                .unwrap()
                .insert(session_id.clone(), request.redactor);
            Ok(SessionHandle {
                id: session_id,
                provider: inner.id.clone(),
            })
        })
    }
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let inner = Arc::clone(&self.inner);
        let sid = session.id.clone();
        Box::pin(async move {
            inner.prompts.lock().unwrap().push(input.prompt);
            let script =
                inner
                    .turns
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(ScriptedTurn::QuickReply {
                        reply_text: "default-reply".to_owned(),
                    });
            let redactor = inner
                .session_redactors
                .lock()
                .unwrap()
                .get(&sid)
                .cloned()
                .unwrap_or_default();
            let (mut sender, stream) = RedactedEventSender::channel(redactor, 64);

            match script {
                ScriptedTurn::PermissionThenReply {
                    request_id,
                    deltas,
                    reply_text,
                } => {
                    let perm_notify = Arc::new(Notify::new());
                    inner
                        .permission_notifiers
                        .lock()
                        .unwrap()
                        .insert(request_id.clone(), Arc::clone(&perm_notify));
                    let provider_id = inner.id.clone();
                    tokio::spawn(async move {
                        let _ = sender
                            .send(AgentEvent::SessionStarted {
                                session_id: sid.clone(),
                                provider: provider_id,
                                model: Some("fake-chat".to_owned()),
                            })
                            .await;
                        for delta in deltas {
                            let _ = sender.send(AgentEvent::MessageDelta { text: delta }).await;
                        }
                        let _ = sender
                            .send(AgentEvent::Request {
                                request_id: request_id.clone(),
                                kind: AgentRequestKind::Permission,
                                title: "Run read command".to_owned(),
                                details: Some("Inspect README".to_owned()),
                                payload: json!({"tool": "read_file"}),
                            })
                            .await;
                        perm_notify.notified().await;
                        let _ = sender
                            .send(AgentEvent::Message {
                                role: MessageRole::Assistant,
                                text: reply_text.clone(),
                                structured_output: None,
                            })
                            .await;
                        let _ = sender
                            .send(AgentEvent::TurnCompleted {
                                session_id: sid,
                                final_text: reply_text,
                                structured_output: None,
                            })
                            .await;
                        sender.finish().await;
                    });
                }
                ScriptedTurn::HoldUntilReleasedOrInterrupted {
                    release,
                    reply_text,
                } => {
                    let int_notify = Arc::new(Notify::new());
                    inner
                        .interrupt_notifiers
                        .lock()
                        .unwrap()
                        .insert(sid.clone(), Arc::clone(&int_notify));
                    tokio::spawn(async move {
                        let _ = sender
                            .send(AgentEvent::MessageDelta {
                                text: "working...".to_owned(),
                            })
                            .await;
                        tokio::select! {
                            () = release.notified() => {
                                let _ = sender
                                    .send(AgentEvent::TurnCompleted {
                                        session_id: sid,
                                        final_text: reply_text,
                                        structured_output: None,
                                    })
                                    .await;
                            }
                            () = int_notify.notified() => {
                                sender.send_error(AgentError::Cancelled).await;
                            }
                        }
                        sender.finish().await;
                    });
                }
                ScriptedTurn::QuickReply { reply_text } => {
                    tokio::spawn(async move {
                        let _ = sender
                            .send(AgentEvent::TurnCompleted {
                                session_id: sid,
                                final_text: reply_text,
                                structured_output: None,
                            })
                            .await;
                        sender.finish().await;
                    });
                }
            }

            Ok(stream)
        })
    }
    fn steer_turn(
        &self,
        _session: &SessionHandle,
        _message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.steer_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        self.inner.interrupt_calls.fetch_add(1, Ordering::SeqCst);
        let notify = self
            .inner
            .interrupt_notifiers
            .lock()
            .unwrap()
            .remove(&session.id);
        Box::pin(async move {
            if let Some(n) = notify {
                n.notify_one();
            }
            Ok(())
        })
    }
    fn respond_to_request(
        &self,
        _session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        let req_id = response.request_id.clone();
        self.inner.responses.lock().unwrap().push(response);
        let notify = self
            .inner
            .permission_notifiers
            .lock()
            .unwrap()
            .remove(&req_id);
        Box::pin(async move {
            if let Some(n) = notify {
                n.notify_one();
            }
            Ok(())
        })
    }
    fn close(&self, _session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async { Ok(()) })
    }
}

async fn send_rpc(conn: &mut Connection, ctx: &RpcContext, payload: &Value) -> Value {
    match conn.handle_text(&payload.to_string(), ctx).await {
        Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected Reply, got {other:?}"),
    }
}

async fn handshaken(ctx: &RpcContext) -> Connection {
    let mut conn = Connection::default();
    let res = send_rpc(
        &mut conn,
        ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "handshake",
            "params": { "protocolVersion": PROTOCOL_VERSION }
        }),
    )
    .await;
    assert_eq!(res["result"]["protocolVersion"], json!(PROTOCOL_VERSION));
    conn
}

async fn wait_until<F, Fut>(timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if f().await {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for chat condition"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn chat_full_flow_streaming_permission_interrupt_pagination_redaction_and_archive() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let db_path = dir.path().join("kern.db");
    let store = Store::open(&db_path).await.unwrap();
    let events = EventBus::new();
    let secrets = SecretRegistry::new();

    // Runtime-constructed secret (never hardcoded as a single literal).
    let secret_a = "kern_chat_live_";
    let secret_b = "topsecret_998877";
    let full_secret = [secret_a, secret_b].concat();
    secrets.register_secret(&full_secret);

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Chat WS".to_owned(),
            root_path: Some(dir.path().to_string_lossy().into_owned()),
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo_path.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let repo_id = ws.repositories[0].id.clone();

    let hold_release = Arc::new(Notify::new());
    let provider = ControlledProvider::new(
        "fake_chat",
        true,
        vec![
            ScriptedTurn::PermissionThenReply {
                request_id: "perm-chat-1".to_owned(),
                deltas: vec!["Hello ".to_owned(), "from chat!".to_owned()],
                reply_text: format!("Done with token={full_secret}"),
            },
            ScriptedTurn::HoldUntilReleasedOrInterrupted {
                release: Arc::clone(&hold_release),
                reply_text: "never reached".to_owned(),
            },
            ScriptedTurn::QuickReply {
                reply_text: "Third reply".to_owned(),
            },
            ScriptedTurn::QuickReply {
                reply_text: "Fourth reply".to_owned(),
            },
        ],
    );

    let providers = ProviderRegistry::new(vec![Arc::new(provider.clone())]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        events.clone(),
        secrets.clone(),
        providers,
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;

    // Without repoId, write permissions must be rejected.
    let bad = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "chat.create",
            "params": { "provider": "fake_chat", "permission": "write_checkout" }
        }),
    )
    .await;
    assert_eq!(bad["error"]["code"], json!(ErrorCode::InvalidParams.code()));

    // write_worktree creates a dedicated worktree under worktrees_root.
    let wt_chat = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "chat.create",
            "params": {
                "repoId": repo_id,
                "provider": "fake_chat",
                "permission": "write_worktree",
                "title": "Worktree Chat"
            }
        }),
    )
    .await;
    let wt_dir = wt_chat["result"]["workingDir"].as_str().unwrap();
    assert!(Path::new(wt_dir).exists());
    assert!(wt_dir.contains("worktrees"));

    // Create a read_only chat on the repo and subscribe to `chat:<id>`.
    let created = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "chat.create",
            "params": {
                "repoId": repo_id,
                "provider": "fake_chat",
                "permission": "read_only",
                "title": "Read Only Chat"
            }
        }),
    )
    .await;
    let chat_id = created["result"]["id"].as_str().unwrap().to_owned();
    let chat_topic = Topic::Chat(chat_id.clone());

    let sub = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "subscribe",
            "params": { "topic": format!("chat:{chat_id}") }
        }),
    )
    .await;
    assert!(
        sub["result"]["topics"]
            .as_array()
            .unwrap()
            .contains(&json!(format!("chat:{chat_id}")))
    );

    let mut bus_rx = events.subscribe();

    // Send first message; provider emits deltas and pauses on permission request.
    let sent1 = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "chat.send",
            "params": { "chatId": chat_id, "text": "Inspect README please" }
        }),
    )
    .await;
    assert!(sent1["result"]["messageId"].is_string());
    assert!(sent1["result"]["turnId"].is_string());

    // Wait until permission request arrives on `chat:<id>`.
    let mut collected_events = Vec::new();
    let mut saw_request = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !saw_request && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(published)) =
            tokio::time::timeout(Duration::from_millis(100), bus_rx.recv()).await
            && published.topics.contains(&chat_topic)
        {
            let safe = redact_notification(published.notification, &secrets);
            if let ServerNotification::ChatEvent(ev) = safe {
                if let AgentEventInfo::Request { ref request_id, .. } = ev.event
                    && request_id == "perm-chat-1"
                {
                    saw_request = true;
                }
                collected_events.push(ev);
            }
        }
    }
    assert!(
        saw_request,
        "expected permission request event on chat:<id>"
    );

    // Respond to permission request via chat.respond.
    let resp_ok = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "chat.respond",
            "params": {
                "chatId": chat_id,
                "requestId": "perm-chat-1",
                "decision": "allow",
                "text": "Approved"
            }
        }),
    )
    .await;
    assert!(resp_ok["error"].is_null());

    // Collect remaining events until TurnCompleted arrives.
    let mut saw_completed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !saw_completed && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(published)) =
            tokio::time::timeout(Duration::from_millis(100), bus_rx.recv()).await
            && published.topics.contains(&chat_topic)
        {
            let safe = redact_notification(published.notification, &secrets);
            if let ServerNotification::ChatEvent(ev) = safe {
                if matches!(ev.event, AgentEventInfo::TurnCompleted { .. }) {
                    saw_completed = true;
                }
                collected_events.push(ev);
            }
        }
    }
    assert!(saw_completed, "expected TurnCompleted event on chat:<id>");

    // Verify deltas had seq=None and non-deltas had seq=Some(_).
    assert!(
        collected_events
            .iter()
            .any(|e| matches!(e.event, AgentEventInfo::MessageDelta { .. }) && e.seq.is_none()),
        "deltas must arrive with seq = None"
    );
    assert!(
        collected_events
            .iter()
            .any(|e| matches!(e.event, AgentEventInfo::TurnCompleted { .. }) && e.seq.is_some()),
        "turn_completed must be persisted with seq = Some"
    );

    // Verify provider received permission response.
    let provider_resps = provider.responses();
    assert_eq!(provider_resps.len(), 1);
    assert_eq!(provider_resps[0].request_id, "perm-chat-1");
    assert_eq!(provider_resps[0].decision, AgentRequestDecision::Approve);

    // Verify secret was redacted in notifications and DB.
    let notif_dump = serde_json::to_string(&collected_events).unwrap();
    assert!(notif_dump.contains("[REDACTED]"));
    assert!(!notif_dump.contains(&full_secret));

    let persisted_events = store.list_chat_events(&chat_id).await.unwrap();
    assert!(
        persisted_events
            .iter()
            .all(|e| !e.payload_json.contains(&full_secret) && e.kind != "message_delta")
    );
    assert!(
        persisted_events
            .iter()
            .any(|e| e.payload_json.contains("[REDACTED]"))
    );

    // Wait for chat to return to idle after turn 1.
    wait_until(Duration::from_secs(3), || async {
        store.get_chat(&chat_id).await.unwrap().status == store::ChatStatus::Idle
    })
    .await;

    // Turn 2: long-running turn -> chat.send returns ChatBusy; chat.interrupt cancels it.
    let sent2 = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "chat.send",
            "params": { "chatId": chat_id, "text": "Start long task" }
        }),
    )
    .await;
    assert!(sent2["error"].is_null());

    let busy = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "chat.send",
            "params": { "chatId": chat_id, "text": "Should fail busy" }
        }),
    )
    .await;
    assert_eq!(busy["error"]["code"], json!(ErrorCode::ChatBusy.code()));

    let interrupted = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "chat.interrupt",
            "params": { "chatId": chat_id }
        }),
    )
    .await;
    assert!(interrupted["error"].is_null());
    assert_eq!(provider.interrupt_calls(), 1);
    assert_eq!(
        store.get_chat(&chat_id).await.unwrap().status,
        store::ChatStatus::Idle
    );

    // Run turns 3 and 4 so we have >= 7 messages for pagination testing.
    for (rpc_id, prompt) in [(10, "Turn three"), (11, "Turn four")] {
        let r = send_rpc(
            &mut conn,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": "chat.send",
                "params": { "chatId": chat_id, "text": prompt }
            }),
        )
        .await;
        assert!(r["error"].is_null());
        wait_until(Duration::from_secs(3), || async {
            store.get_chat(&chat_id).await.unwrap().status == store::ChatStatus::Idle
        })
        .await;
    }

    // Walk paginated history backwards with limit=2 and verify ascending order, no overlaps, no gaps.
    let mut all_pages_rev: Vec<Vec<Value>> = Vec::new();
    let mut before_seq: Option<i64> = None;
    loop {
        let mut params = json!({ "chatId": chat_id, "limit": 2 });
        if let Some(b) = before_seq {
            params["beforeSeq"] = json!(b);
        }
        let page = send_rpc(
            &mut conn,
            &ctx,
            &json!({ "jsonrpc": "2.0", "id": 20, "method": "chat.get", "params": params }),
        )
        .await;
        let msgs = page["result"]["messages"].as_array().unwrap().clone();
        assert!(!msgs.is_empty());
        // Within each page, seq must be strictly ascending.
        for pair in msgs.windows(2) {
            assert!(pair[0]["seq"].as_i64().unwrap() < pair[1]["seq"].as_i64().unwrap());
        }
        all_pages_rev.push(msgs);
        before_seq = page["result"]["nextBeforeSeq"].as_i64();
        if before_seq.is_none() {
            break;
        }
    }
    assert!(all_pages_rev.len() >= 3, "expected multiple pages");
    all_pages_rev.reverse();
    let flattened: Vec<i64> = all_pages_rev
        .into_iter()
        .flatten()
        .map(|m| m["seq"].as_i64().unwrap())
        .collect();
    let expected_seqs: Vec<i64> = (1..=i64::try_from(flattened.len()).unwrap()).collect();
    assert_eq!(flattened, expected_seqs, "pagination had gaps or overlaps");

    // Archive hides the chat from default chat.list.
    let archived = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "chat.archive",
            "params": { "chatId": chat_id }
        }),
    )
    .await;
    assert_eq!(archived["result"]["status"], json!("archived"));

    let list_default = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 31, "method": "chat.list", "params": {} }),
    )
    .await;
    let default_ids: Vec<&str> = list_default["result"]["chats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(!default_ids.contains(&chat_id.as_str()));

    let list_all = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "chat.list",
            "params": { "includeArchived": true }
        }),
    )
    .await;
    let all_ids: Vec<&str> = list_all["result"]["chats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(all_ids.contains(&chat_id.as_str()));

    // Startup recovery flips any chat stuck in `running` back to `idle` with a turn_failed event.
    let wt_chat_id = wt_chat["result"]["id"].as_str().unwrap().to_owned();
    store
        .update_chat_status(&wt_chat_id, store::ChatStatus::Running)
        .await
        .unwrap();
    let recovered = ctx.chats.recover_on_startup().await.unwrap();
    assert_eq!(recovered, vec![wt_chat_id.clone()]);
    assert_eq!(
        store.get_chat(&wt_chat_id).await.unwrap().status,
        store::ChatStatus::Idle
    );
    let wt_events = store.list_chat_events(&wt_chat_id).await.unwrap();
    assert!(wt_events.iter().any(|e| e.kind == "turn_failed"));

    // Confirm raw secret never reached kern.db bytes.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(store.pool())
        .await
        .unwrap();
    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(full_secret.len())
            .any(|w| w == full_secret.as_bytes()),
        "raw secret leaked into kern.db"
    );
}

#[tokio::test]
async fn chat_steer_queues_when_provider_lacks_steer_and_runs_after_turn() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();

    let release_turn1 = Arc::new(Notify::new());
    let provider = ControlledProvider::new(
        "no_steer_fake",
        false, // steer capability = false
        vec![
            ScriptedTurn::HoldUntilReleasedOrInterrupted {
                release: Arc::clone(&release_turn1),
                reply_text: "First turn done".to_owned(),
            },
            ScriptedTurn::QuickReply {
                reply_text: "Queued follow-up done".to_owned(),
            },
        ],
    );

    let providers = ProviderRegistry::new(vec![Arc::new(provider.clone())]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        providers,
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;

    // Create chat without repo (read_only).
    let created = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "chat.create",
            "params": {
                "provider": "no_steer_fake",
                "permission": "read_only",
                "title": "No Steer Chat"
            }
        }),
    )
    .await;
    let chat_id = created["result"]["id"].as_str().unwrap().to_owned();

    // Start turn 1 (holds until released).
    let sent = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "chat.send",
            "params": { "chatId": chat_id, "text": "Initial question" }
        }),
    )
    .await;
    assert!(sent["error"].is_null());

    // Call chat.steer twice while turn 1 is running.
    let steer1 = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "chat.steer",
            "params": { "chatId": chat_id, "text": "Queued note 1" }
        }),
    )
    .await;
    assert_eq!(steer1["result"]["delivery"], json!("queued"));

    let steer2 = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "chat.steer",
            "params": { "chatId": chat_id, "text": "Queued note 2" }
        }),
    )
    .await;
    assert_eq!(steer2["result"]["delivery"], json!("queued"));

    // Provider must NEVER have received steer_turn.
    assert_eq!(provider.steer_calls(), 0);

    // Queued messages are persisted as `queued`.
    let queued_before = store.list_queued_chat_messages(&chat_id).await.unwrap();
    assert_eq!(queued_before.len(), 2);

    // Release turn 1 -> queued messages should automatically trigger turn 2 in order!
    release_turn1.notify_one();

    wait_until(Duration::from_secs(5), || async {
        store.get_chat(&chat_id).await.unwrap().status == store::ChatStatus::Idle
            && provider.prompts().len() >= 2
    })
    .await;

    assert_eq!(provider.steer_calls(), 0);
    let prompts = provider.prompts();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0], "Initial question");
    assert_eq!(prompts[1], "Queued note 1\n\nQueued note 2");

    // Both queued messages are now marked `sent` (no remaining queued messages).
    assert!(
        store
            .list_queued_chat_messages(&chat_id)
            .await
            .unwrap()
            .is_empty()
    );
    let history = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "chat.get",
            "params": { "chatId": chat_id }
        }),
    )
    .await;
    let msgs = history["result"]["messages"].as_array().unwrap();
    let q1 = msgs
        .iter()
        .find(|m| m["text"] == json!("Queued note 1"))
        .unwrap();
    let q2 = msgs
        .iter()
        .find(|m| m["text"] == json!("Queued note 2"))
        .unwrap();
    assert_eq!(q1["state"], json!("sent"));
    assert_eq!(q2["state"], json!("sent"));
    assert!(
        msgs.iter()
            .any(|m| m["role"] == json!("assistant") && m["text"] == json!("Queued follow-up done"))
    );
}

#[tokio::test]
async fn a_session_knows_its_project_and_reads_its_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let store = Store::open(&data_dir.join("kern.db")).await.unwrap();
    let repo = |name: &str| NewRepository {
        name: name.to_owned(),
        path: init_temp_repo(dir.path(), name)
            .to_string_lossy()
            .into_owned(),
        stack: RepoStack::Rust,
        package_manager: None,
        commands: RepoCommands::default(),
        port: None,
        env_files: vec!["private.txt".to_owned()],
    };
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
            root_path: None,
            repositories: vec![repo("api"), repo("docs"), repo("web")],
        })
        .await
        .unwrap();
    let find = |name: &str| {
        let repos = &workspace.repositories;
        repos.iter().find(|repo| repo.name == name).unwrap().clone()
    };
    let (api, docs, web) = (find("api"), find("docs"), find("web"));
    let quick = || ScriptedTurn::QuickReply {
        reply_text: "ok".to_owned(),
    };
    let provider = ControlledProvider::new("fake", true, vec![quick(), quick()]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: data_dir.clone(),
            logs_dir: data_dir.join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(provider.clone())]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;
    let project = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "project.create", "params": {
            "workspaceId": workspace.workspace.id, "name": "Tienda",
            "goal": "Vender por internet", "repoIds": [api.id, web.id]
        }}),
    )
    .await["result"]["id"]
        .clone();

    for (repo_id, permission) in [(None, "read_only"), (Some(&api.id), "write_checkout")] {
        let thread = send_rpc(
            &mut conn,
            &ctx,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "thread.create", "params": {
                "projectId": project, "repoId": repo_id, "provider": "fake",
                "permission": permission, "title": "Charla"
            }}),
        )
        .await;
        let sent = send_rpc(
            &mut conn,
            &ctx,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "chat.send", "params": {
                "chatId": thread["result"]["chatId"], "text": "Hola"
            }}),
        )
        .await;
        assert!(sent["error"].is_null(), "{sent}");
    }

    let opened = provider.inner.opened.lock().unwrap().clone();
    let [talk, work] = &opened[..] else {
        panic!("expected two sessions, got {}", opened.len());
    };
    for request in [talk, work] {
        for text in ["Tienda", "Vender por internet", &api.path, &web.path] {
            assert!(request.instructions.contains(text), "missing {text}");
        }
        assert!(!request.instructions.contains(&docs.path));
        let profile = request.sandbox_profile.as_deref().unwrap();
        assert!(profile.contains(&format!("{}/private.txt", web.path)));
    }
    assert_eq!(
        talk.readable_roots,
        [PathBuf::from(&api.path), PathBuf::from(&web.path)]
    );
    assert_eq!(talk.writable_roots, Vec::<PathBuf>::new());
    assert_eq!(work.readable_roots, [PathBuf::from(&web.path)]);
    assert_eq!(work.writable_roots, [PathBuf::from(&api.path)]);
}

#[tokio::test]
async fn asking_for_work_proposes_tasks_that_wait_until_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let store = Store::open(&data_dir.join("kern.db")).await.unwrap();
    let repo = init_temp_repo(dir.path(), "app");
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let task = |key: &str, depends_on: &[&str], stage: &str| {
        json!({ "key": key, "title": format!("Task {key}"), "summary": "Hace algo",
                "criteria": ["Funciona"], "zones": [{ "repo": "app", "paths": [key] }],
                "dependsOn": depends_on, "size": "normal", "stage": stage })
    };
    let proposal = |tasks: Vec<Value>| ScriptedTurn::QuickReply {
        reply_text: json!({
            "summary": "Reportes",
            "stages": [{ "name": "Base", "summary": "Lo primero" },
                       { "name": "Extra", "summary": "Después" }],
            "tasks": tasks,
        })
        .to_string(),
    };
    let provider = ControlledProvider::new(
        "fake",
        true,
        vec![
            ScriptedTurn::QuickReply {
                reply_text: "Entendido: reportes.\n[[kern:tasks]]".to_owned(),
            },
            proposal(vec![
                task("api", &[], "Base"),
                task("web", &["api"], "Base"),
                task("export", &["web"], "Extra"),
            ]),
            proposal(vec![
                task("api", &[], "Base"),
                task("web", &["api"], "Base"),
                task("export", &["web"], "Extra"),
            ]),
        ],
    );
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: data_dir.clone(),
            logs_dir: data_dir.join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(provider.clone())]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;
    macro_rules! ok {
        ($method:expr, $params:expr) => {{
            let response = send_rpc(
                &mut conn,
                &ctx,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": $method, "params": $params }),
            )
            .await;
            assert!(response["error"].is_null(), "{}: {response}", $method);
            response["result"].clone()
        }};
    }
    macro_rules! version {
        ($thread:expr, $count:expr) => {{
            let started = std::time::Instant::now();
            loop {
                let state = ok!("thread.backlog_versions", json!({ "threadId": $thread }));
                assert!(state["error"].is_null(), "{state}");
                if state["versions"].as_array().unwrap().len() == $count
                    && state["running"] == json!(false)
                {
                    break state["versions"][$count - 1].clone();
                }
                assert!(started.elapsed() < Duration::from_secs(20), "{state}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }};
    }
    let project = ok!(
        "project.create",
        json!({ "workspaceId": workspace.workspace.id, "name": "Tienda",
                "repoIds": [workspace.repositories[0].id] })
    );
    let thread = ok!(
        "thread.create",
        json!({ "projectId": project["id"], "provider": "fake",
                "permission": "read_only", "title": "Charla" })
    );
    let thread_id = thread["id"].clone();
    let _ = ok!(
        "chat.send",
        json!({ "chatId": thread["chatId"], "text": "Quiero reportes" })
    );

    // The marker in the reply starts the orchestrator, read-only.
    let asked = version!(thread_id, 1);
    // Questions are asked in the chat before the orchestrator runs: never here.
    assert_eq!(asked["questions"], json!([]));
    assert_eq!(asked["items"].as_array().unwrap().len(), 3);
    let orchestrator = provider.inner.opened.lock().unwrap()[1].clone();
    assert_eq!(orchestrator.role, "orchestrator");
    assert_eq!(
        orchestrator.permission_mode,
        agents::PermissionMode::ReadOnly
    );
    assert!(orchestrator.writable_roots.is_empty());
    assert!(provider.prompts()[1].contains("Quiero reportes"));
    let _ = ok!(
        "thread.backlog_message",
        json!({ "threadId": thread_id, "message": "Solo en CSV" })
    );
    let adjusted = version!(thread_id, 2);
    assert_eq!(adjusted["items"].as_array().unwrap().len(), 3);
    let board = ok!("thread.board", json!({ "threadId": thread_id }));
    assert_eq!(
        board["cards"],
        json!([]),
        "nothing exists before confirming"
    );

    // The user swaps the agent of one step: a version records the change.
    let advised = ok!(
        "thread.plan_advise",
        json!({ "threadId": thread_id, "version": 2, "step": "developer",
                "provider": "fake", "model": "modelo-x" })
    );
    assert_eq!(advised["version"], json!(3));
    assert_eq!(
        advised["edit"],
        json!({ "type": "advised", "step": "developer", "provider": "fake",
                "model": "modelo-x" })
    );
    // The step differs from the project workflow, so it is listed as an exception.
    let developer = advised["advice"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == json!("developer"))
        .unwrap()
        .clone();
    assert_eq!(developer["model"], json!("modelo-x"));
    // A change on a version that is no longer the latest is refused.
    let stale = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 10, "method": "thread.plan_classify",
                 "params": { "threadId": thread_id, "version": 2, "kind": "task" } }),
    )
    .await;
    assert!(stale["error"].is_object(), "{stale}");

    let approved = ok!(
        "thread.backlog_approve",
        json!({ "threadId": thread_id, "version": 3 })
    );
    assert!(approved["approvedAt"].is_string());
    assert!(approved["items"][2]["featureId"].is_null(), "next stage");
    let after_approval = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 11, "method": "thread.plan_classify",
                 "params": { "threadId": thread_id, "version": 3, "kind": "set" } }),
    )
    .await;
    assert!(after_approval["error"].is_object(), "{after_approval}");
    let board = ok!("thread.board", json!({ "threadId": thread_id }));
    let cards = board["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    for card in cards {
        // Nobody wrote code yet: planned or still being planned.
        assert!(
            card["column"] == json!("backlog") || card["column"] == json!("todo"),
            "{card}"
        );
        let feature = card["feature"]["id"].clone();
        let brief = ok!("feature.brief", json!({ "featureId": feature }));
        assert!(brief.to_string().contains("approvedAt"), "{brief}");
    }
    // Confirming twice does not create the tasks again.
    let _ = ok!(
        "thread.backlog_approve",
        json!({ "threadId": thread_id, "version": 3 })
    );
    let board = ok!("thread.board", json!({ "threadId": thread_id }));
    assert_eq!(board["cards"].as_array().unwrap().len(), 2);
    assert_eq!(provider.inner.opened.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn one_task_starts_without_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let store = Store::open(&data_dir.join("kern.db")).await.unwrap();
    let repo = init_temp_repo(dir.path(), "app");
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
            root_path: None,
            repositories: vec![NewRepository {
                name: "app".to_owned(),
                path: repo.to_string_lossy().into_owned(),
                stack: RepoStack::Rust,
                package_manager: None,
                commands: RepoCommands::default(),
                port: None,
                env_files: vec![],
            }],
        })
        .await
        .unwrap();
    let provider = ControlledProvider::new(
        "fake",
        true,
        vec![
            ScriptedTurn::QuickReply {
                reply_text: "Voy a quitar la página.\n[[kern:tasks]]".to_owned(),
            },
            ScriptedTurn::QuickReply {
                reply_text: json!({
                    "summary": "Quitar la página de documentos",
                    "stages": [],
                    "workflow": { "route": "short", "reason": "Es un cambio chico",
                                  "steps": [{ "step": "developer", "provider": "fake",
                                              "model": "", "reason": "Alcanza con el modelo actual" }] },
                    "tasks": [{ "key": "quitar", "title": "Quitar la página",
                                "summary": "Borra la página y sus enlaces",
                                "criteria": ["No quedan enlaces a la página"],
                                "zones": [{ "repo": "app", "paths": ["docs"] }],
                                "dependsOn": [], "size": "small", "stage": "" }],
                })
                .to_string(),
            },
        ],
    );
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: data_dir.clone(),
            logs_dir: data_dir.join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(provider.clone())]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;
    macro_rules! ok {
        ($method:expr, $params:expr) => {{
            let response = send_rpc(
                &mut conn,
                &ctx,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": $method, "params": $params }),
            )
            .await;
            assert!(response["error"].is_null(), "{}: {response}", $method);
            response["result"].clone()
        }};
    }
    macro_rules! version {
        ($thread:expr, $count:expr) => {{
            let started = std::time::Instant::now();
            loop {
                let state = ok!("thread.backlog_versions", json!({ "threadId": $thread }));
                assert!(state["error"].is_null(), "{state}");
                if state["versions"].as_array().unwrap().len() == $count
                    && state["running"] == json!(false)
                {
                    break state["versions"][$count - 1].clone();
                }
                assert!(started.elapsed() < Duration::from_secs(20), "{state}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }};
    }
    let project = ok!(
        "project.create",
        json!({ "workspaceId": workspace.workspace.id, "name": "Tienda",
                "repoIds": [workspace.repositories[0].id] })
    );
    let thread = ok!(
        "thread.create",
        json!({ "projectId": project["id"], "provider": "fake",
                "permission": "read_only", "title": "Charla" })
    );
    let thread_id = thread["id"].clone();
    let _ = ok!(
        "chat.send",
        json!({ "chatId": thread["chatId"], "text": "Quiero borrar documentos" })
    );

    let proposed = version!(thread_id, 1);
    assert_eq!(proposed["kind"], json!("task"));
    // Nobody confirmed it: one task starts by itself.
    assert!(
        proposed["approvedAt"].is_string() || {
            let latest = ok!("thread.backlog", json!({ "threadId": thread_id }));
            latest["backlog"]["approvedAt"].is_string()
        }
    );
    let latest = ok!("thread.backlog", json!({ "threadId": thread_id }));
    assert!(
        latest["backlog"]["items"][0]["featureId"].is_string(),
        "{latest}"
    );
    let board = ok!("thread.board", json!({ "threadId": thread_id }));
    assert_eq!(board["cards"].as_array().unwrap().len(), 1);
    // The plan keeps the route and only the steps that differ from the project.
    assert_eq!(latest["backlog"]["route"], json!("short"));
    assert_eq!(
        latest["backlog"]["routeReason"],
        json!("Es un cambio chico")
    );
    let advice = latest["backlog"]["advice"].as_array().unwrap();
    assert!(
        advice.iter().any(|step| {
            step["step"] == json!("developer")
                && step["note"] == json!("Alcanza con el modelo actual")
        }),
        "{advice:?}"
    );
}
