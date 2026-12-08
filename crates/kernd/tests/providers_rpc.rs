#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents::{
    AgentProvider, AuthState, ClaudeProvider, CodexProvider, CursorProvider, FakeProvider,
    ProcessSupervisor, ProviderCapabilities, ProviderModel, ProviderRegistry, ProviderStatus,
    ProviderStatusNote, SpawnSpec,
};
use kern_core::FakeClock;
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::{SecretRegistry, redact_notification};
use protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::TryRecvError;

async fn build_ctx(providers: ProviderRegistry) -> (tempfile::TempDir, RpcContext) {
    let data_dir = tempfile::tempdir().unwrap();
    let store = store::Store::open(&data_dir.path().join("kern.db"))
        .await
        .unwrap();
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: data_dir.path().to_path_buf(),
            logs_dir: data_dir.path().join("logs"),
        },
        store,
        EventBus::new(),
        SecretRegistry::new(),
        providers,
        git::GitConfig::new(data_dir.path().join("worktrees")),
    );
    (data_dir, ctx)
}

async fn send_rpc(conn: &mut Connection, ctx: &RpcContext, payload: &Value) -> Value {
    match conn.handle_text(&payload.to_string(), ctx).await {
        Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected Outcome::Reply, got {other:?}"),
    }
}

async fn handshaken_connection(ctx: &RpcContext) -> Connection {
    let mut conn = Connection::default();
    let reply = send_rpc(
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
    assert_eq!(reply["result"]["protocolVersion"], json!(PROTOCOL_VERSION));
    conn
}

/// Drains every currently queued notification that `conn` would receive on its
/// WebSocket loop, running the exact `should_receive` -> `redact_notification`
/// -> `into_envelope` pipeline used by `kernd::server`.
fn drain_delivered_notifications(
    conn: &Connection,
    ctx: &RpcContext,
    rx: &mut tokio::sync::broadcast::Receiver<kernd::events::PublishedEvent>,
) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(event) => {
                if conn.should_receive(&event.topics) {
                    let safe = redact_notification(event.notification, &ctx.secrets);
                    let envelope = safe.into_envelope().unwrap();
                    out.push(serde_json::to_value(envelope).unwrap());
                }
            }
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            Err(TryRecvError::Lagged(skipped)) => panic!("notification bus lagged by {skipped}"),
        }
    }
    out
}

fn fixture_script(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("agents")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

#[tokio::test]
async fn providers_rpc_list_reports_states_and_respects_ttl_cache() {
    let clock = Arc::new(FakeClock::new(1_796_229_480_000));

    let p_installed = Arc::new(
        FakeProvider::from_jsonl_str("")
            .with_id("claude")
            .with_display_name("Claude Code")
            .with_status(ProviderStatus {
                installed: true,
                version: Some("1.2.3".to_owned()),
                authenticated: AuthState::Authenticated,
                binary_path: Some(PathBuf::from("/Users/secretuser/.local/bin/claude")),
                status_note: None,
            })
            .with_models(vec![ProviderModel {
                id: "claude-sonnet-4-5".to_owned(),
                name: "Claude Sonnet 4.5".to_owned(),
                is_default: true,
                efforts: Vec::new(),
            }]),
    );

    let p_missing = Arc::new(
        FakeProvider::from_jsonl_str("")
            .with_id("codex")
            .with_display_name("Codex")
            .with_status(ProviderStatus {
                installed: false,
                version: None,
                authenticated: AuthState::Unknown,
                binary_path: None,
                status_note: Some(ProviderStatusNote::BinaryNotFound),
            })
            .with_capabilities(ProviderCapabilities {
                live_session: true,
                resume: true,
                structured_output: true,
                steer: true,
                interrupt: true,
                interactive_permissions: true,
                token_usage: true,
                cost: false,
            })
            .with_models(vec![]),
    );

    let p_unauth = Arc::new(
        FakeProvider::from_jsonl_str("")
            .with_id("cursor")
            .with_display_name("Cursor")
            .with_status(ProviderStatus {
                installed: true,
                version: Some("0.99.0".to_owned()),
                authenticated: AuthState::Unauthenticated,
                binary_path: None,
                status_note: None,
            })
            .with_models(vec![ProviderModel {
                id: "auto".to_owned(),
                name: "Auto".to_owned(),
                is_default: true,
                efforts: Vec::new(),
            }]),
    );

    let registry = ProviderRegistry::with_clock_and_ttl(
        vec![
            Arc::clone(&p_installed) as Arc<dyn AgentProvider>,
            Arc::clone(&p_missing) as Arc<dyn AgentProvider>,
            Arc::clone(&p_unauth) as Arc<dyn AgentProvider>,
        ],
        clock.clone(),
        Duration::from_secs(60),
    );

    let (_dir, ctx) = build_ctx(registry).await;
    let mut conn = handshaken_connection(&ctx).await;

    // 1. Initial call populates cache.
    let first = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "providers.list" }),
    )
    .await;
    let res1 = &first["result"];
    assert_eq!(res1["cached"], json!(false));
    let list = res1["providers"].as_array().unwrap();
    assert_eq!(list.len(), 3);

    assert_eq!(list[0]["id"], json!("claude"));
    assert_eq!(list[0]["name"], json!("Claude Code"));
    assert_eq!(list[0]["installed"], json!(true));
    assert_eq!(list[0]["version"], json!("1.2.3"));
    assert_eq!(list[0]["authenticated"], json!("authenticated"));
    assert!(list[0].get("statusNote").is_none());
    assert!(list[0].get("binaryPath").is_none());
    assert!(list[0].get("details").is_none());
    assert_eq!(list[0]["capabilities"]["liveSession"], json!(true));
    assert_eq!(list[0]["models"][0]["id"], json!("claude-sonnet-4-5"));
    assert!(list[0]["checkedAt"].as_str().is_some());

    assert_eq!(list[1]["id"], json!("codex"));
    assert_eq!(list[1]["installed"], json!(false));
    assert_eq!(list[1]["authenticated"], json!("unknown"));
    assert_eq!(list[1]["statusNote"], json!("binary_not_found"));
    assert_eq!(list[1]["capabilities"]["cost"], json!(false));

    assert_eq!(list[2]["id"], json!("cursor"));
    assert_eq!(list[2]["installed"], json!(true));
    assert_eq!(list[2]["authenticated"], json!("unauthenticated"));

    assert_eq!(p_installed.status_call_count(), 1);
    assert_eq!(p_missing.status_call_count(), 1);
    assert_eq!(p_unauth.status_call_count(), 1);

    // 2. Second call within TTL returns cached: true without calling status().
    clock.advance_secs(20);
    let second = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "providers.list", "params": {} }),
    )
    .await;
    assert_eq!(second["result"]["cached"], json!(true));
    assert_eq!(second["result"]["checkedAt"], res1["checkedAt"]);
    assert_eq!(second["result"]["expiresAt"], res1["expiresAt"]);
    assert_eq!(p_installed.status_call_count(), 1);

    // 3. Advancing FakeClock past TTL re-queries and updates checkedAt and expiresAt.
    clock.advance_secs(41);
    let third = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "providers.list" }),
    )
    .await;
    assert_eq!(third["result"]["cached"], json!(false));
    assert_ne!(third["result"]["checkedAt"], res1["checkedAt"]);
    assert_ne!(third["result"]["expiresAt"], res1["expiresAt"]);
    assert_eq!(p_installed.status_call_count(), 2);
}

#[tokio::test]
async fn providers_rpc_spy_supervisor_verifies_passive_checks_only() {
    type RecordedSpawn = (String, Vec<String>);
    let recorded_spawns: Arc<Mutex<Vec<RecordedSpawn>>> = Arc::new(Mutex::new(Vec::new()));
    let spy_clone = Arc::clone(&recorded_spawns);

    let supervisor =
        ProcessSupervisor::new().with_spawn_observer(Arc::new(move |spec: &SpawnSpec| {
            spy_clone
                .lock()
                .unwrap()
                .push((spec.program.clone(), spec.args.clone()));
        }));
    let proc_registry = supervisor.registry();

    let claude = Arc::new(
        ClaudeProvider::with_binary(fixture_script("fake-claude.sh"))
            .with_supervisor(supervisor.clone()),
    );
    let codex = Arc::new(
        CodexProvider::with_binary(fixture_script("fake-codex.sh"))
            .with_supervisor(supervisor.clone()),
    );
    let cursor = Arc::new(
        CursorProvider::with_binary(fixture_script("fake-cursor-agent.sh"))
            .with_supervisor(supervisor),
    );

    let registry = ProviderRegistry::new(vec![
        claude as Arc<dyn AgentProvider>,
        codex as Arc<dyn AgentProvider>,
        cursor as Arc<dyn AgentProvider>,
    ]);

    let (_dir, ctx) = build_ctx(registry).await;
    let mut conn = handshaken_connection(&ctx).await;

    let list_reply = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "providers.list" }),
    )
    .await;
    assert_eq!(
        list_reply["result"]["providers"].as_array().unwrap().len(),
        3
    );

    let refresh_reply = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "providers.refresh" }),
    )
    .await;
    assert_eq!(refresh_reply["result"]["changed"], json!(false));

    let spawns = recorded_spawns.lock().unwrap().clone();
    // Asking for the models starts no turn, MCP server or hook, and happens once.
    let model_lists: [&[&str]; 3] = [
        &[
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
        ],
        &["app-server"],
        &["models"],
    ];
    for expected in model_lists {
        let times = spawns.iter().filter(|(_, args)| args == expected).count();
        assert_eq!(times, 1, "{expected:?} in {spawns:?}");
    }
    let spawns: Vec<RecordedSpawn> = spawns
        .into_iter()
        .filter(|(_, args)| !model_lists.iter().any(|expected| args == expected))
        .collect();
    // 3 providers x 2 commands (--version + auth check) x 2 RPC calls = 12 spawns.
    assert_eq!(spawns.len(), 12, "unexpected spawns: {spawns:?}");

    for (program, args) in &spawns {
        let allowed = args == &vec!["--version".to_owned()]
            || args == &vec!["auth".to_owned(), "status".to_owned()]
            || args == &vec!["login".to_owned(), "status".to_owned()]
            || args == &vec!["status".to_owned()];
        assert!(
            allowed,
            "forbidden non-passive spawn detected: program={program} args={args:?}"
        );
        for forbidden in ["-p", "app-server", "--mcp-config", "--settings", "--hooks"] {
            assert!(
                !args.iter().any(|a| a == forbidden),
                "forbidden arg '{forbidden}' in spawn {args:?}"
            );
        }
        assert_ne!(args, &vec!["login".to_owned()], "interactive login spawned");
    }

    assert!(
        proc_registry.is_empty(),
        "ProcessRegistry must be empty after passive checks"
    );
}

#[tokio::test]
async fn providers_rpc_refresh_emits_providers_changed_only_on_state_change() {
    let clock = Arc::new(FakeClock::new(1_796_229_480_000));
    let provider = Arc::new(
        FakeProvider::from_jsonl_str("")
            .with_id("claude")
            .with_display_name("Claude Code")
            .with_status(ProviderStatus {
                installed: true,
                version: Some("1.2.3".to_owned()),
                authenticated: AuthState::Unauthenticated,
                binary_path: None,
                status_note: None,
            }),
    );

    let registry = ProviderRegistry::with_clock_and_ttl(
        vec![Arc::clone(&provider) as Arc<dyn AgentProvider>],
        clock.clone(),
        Duration::from_secs(60),
    );

    let (_dir, ctx) = build_ctx(registry).await;
    let mut conn = handshaken_connection(&ctx).await;
    let mut event_rx = ctx.events.subscribe();

    // Subscribe to `system`.
    let sub = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "subscribe", "params": { "topic": "system" } }),
    )
    .await;
    assert_eq!(sub["result"]["topics"], json!(["system"]));

    // Prime baseline with providers.list.
    let list = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "providers.list" }),
    )
    .await;
    assert_eq!(
        list["result"]["providers"][0]["authenticated"],
        json!("unauthenticated")
    );
    assert!(drain_delivered_notifications(&conn, &ctx, &mut event_rx).is_empty());

    // Refresh without changes -> changed: false, NO providers.changed notification.
    let no_change = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "providers.refresh" }),
    )
    .await;
    assert_eq!(no_change["result"]["changed"], json!(false));
    assert!(
        drain_delivered_notifications(&conn, &ctx, &mut event_rx).is_empty(),
        "must not publish providers.changed when nothing changed"
    );

    // Flip provider to authenticated -> refresh returns changed: true and publishes providers.changed once.
    provider.set_status(ProviderStatus {
        installed: true,
        version: Some("1.2.3".to_owned()),
        authenticated: AuthState::Authenticated,
        binary_path: None,
        status_note: None,
    });
    clock.advance_secs(5);

    let changed = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "providers.refresh" }),
    )
    .await;
    assert_eq!(changed["result"]["changed"], json!(true));
    assert_eq!(
        changed["result"]["providers"][0]["authenticated"],
        json!("authenticated")
    );

    let notifications = drain_delivered_notifications(&conn, &ctx, &mut event_rx);
    assert_eq!(
        notifications.len(),
        1,
        "expected exactly one providers.changed notification, got: {notifications:?}"
    );
    assert_eq!(notifications[0]["method"], json!("providers.changed"));
    assert!(notifications[0].get("id").is_none());
    assert_eq!(
        notifications[0]["params"]["providers"][0]["authenticated"],
        json!("authenticated")
    );

    // Subsequent refresh without changes -> changed: false and no extra notification.
    let second_refresh = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "providers.refresh" }),
    )
    .await;
    assert_eq!(second_refresh["result"]["changed"], json!(false));
    assert!(drain_delivered_notifications(&conn, &ctx, &mut event_rx).is_empty());
}

#[tokio::test]
async fn providers_rpc_privacy_never_leaks_account_data_in_list_refresh_or_changed() {
    let dir = tempfile::tempdir().unwrap();
    let login_flag = dir.path().join("codex_logged_in");

    // Assemble synthetic account data at runtime from parts.
    let email = ["dev", ".", "user", "@", "kern-private", ".", "test"].concat();
    let name = ["Diana", " ", "Developer"].concat();
    let org = ["SecretOrg", "-", "4242"].concat();
    let logged_in_line = format!("Logged in as {email} ({name}, org {org})");

    let claude_bin = write_executable_script(
        dir.path(),
        "claude-priv.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then printf 'claude 1.2.3 (Claude Code {org})\\n'; exit 0; fi\n\
             if [ \"${{1:-}}\" = \"auth\" ] && [ \"${{2:-}}\" = \"status\" ]; then printf '%s\\n' '{logged_in_line}'; exit 0; fi\n\
             exit 2\n",
        ),
    );
    let codex_bin = write_executable_script(
        dir.path(),
        "codex-priv.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then printf 'codex-cli 0.42.1-fixture ({name})\\n'; exit 0; fi\n\
             if [ \"${{1:-}}\" = \"login\" ] && [ \"${{2:-}}\" = \"status\" ]; then\n\
               if [ -f '{}' ]; then\n\
                 printf '%s\\n' '{logged_in_line}'\n\
                 exit 0\n\
               else\n\
                 printf 'Not logged in\\n'\n\
                 exit 1\n\
               fi\n\
             fi\n\
             exit 2\n",
            login_flag.display()
        ),
    );
    let cursor_bin = write_executable_script(
        dir.path(),
        "cursor-priv.sh",
        &format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then printf 'cursor-agent 0.99.0-fixture ({email})\\n'; exit 0; fi\n\
             if [ \"${{1:-}}\" = \"status\" ]; then printf '%s\\n' '{logged_in_line}'; exit 0; fi\n\
             exit 2\n",
        ),
    );

    let registry = ProviderRegistry::new(vec![
        Arc::new(ClaudeProvider::with_binary(&claude_bin)) as Arc<dyn AgentProvider>,
        Arc::new(CodexProvider::with_binary(&codex_bin)) as Arc<dyn AgentProvider>,
        Arc::new(CursorProvider::with_binary(&cursor_bin)) as Arc<dyn AgentProvider>,
    ]);

    let (_store_dir, ctx) = build_ctx(registry).await;
    let mut conn = handshaken_connection(&ctx).await;
    let mut event_rx = ctx.events.subscribe();

    let _ = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "subscribe", "params": { "topic": "system" } }),
    )
    .await;

    // 1. Initial list: claude & cursor authenticated, codex unauthenticated.
    let list_reply = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "providers.list" }),
    )
    .await;

    // 2. Flip codex to logged in and call providers.refresh to trigger providers.changed.
    std::fs::write(&login_flag, "1").unwrap();
    let refresh_reply = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "providers.refresh" }),
    )
    .await;

    let notifications = drain_delivered_notifications(&conn, &ctx, &mut event_rx);
    assert_eq!(notifications.len(), 1);
    let changed_notif = &notifications[0];
    assert_eq!(changed_notif["method"], json!("providers.changed"));

    assert_eq!(refresh_reply["result"]["changed"], json!(true));
    let providers = refresh_reply["result"]["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 3);
    assert_eq!(providers[0]["authenticated"], json!("authenticated"));
    assert_eq!(providers[0]["version"], json!("1.2.3"));
    assert_eq!(providers[1]["authenticated"], json!("authenticated"));
    assert_eq!(providers[1]["version"], json!("0.42.1-fixture"));
    assert_eq!(providers[2]["authenticated"], json!("authenticated"));
    assert_eq!(providers[2]["version"], json!("0.99.0-fixture"));

    for provider in providers {
        let obj = provider.as_object().unwrap();
        assert!(!obj.contains_key("details"));
        assert!(!obj.contains_key("binaryPath"));
    }

    // Verify no account data or '@' appears in list, refresh, or providers.changed.
    for (label, payload) in [
        ("providers.list", &list_reply),
        ("providers.refresh", &refresh_reply),
        ("providers.changed", changed_notif),
    ] {
        let serialized = serde_json::to_string(payload).unwrap();
        for forbidden in [&email, &name, &org, &"@".to_owned()] {
            assert!(
                !serialized.contains(forbidden),
                "{label} leaked '{forbidden}': {serialized}"
            );
        }
    }
}
