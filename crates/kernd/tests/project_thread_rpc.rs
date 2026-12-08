#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::time::Duration;

use agents::{AgentEvent, FakeProvider, ProviderRegistry};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::SecretRegistry;
use protocol::{ErrorCode, PROTOCOL_VERSION};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

async fn call(conn: &mut Connection, ctx: &RpcContext, method: &str, params: Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    match conn.handle_text(&request.to_string(), ctx).await {
        Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected Reply, got {other:?}"),
    }
}

async fn ok(conn: &mut Connection, ctx: &RpcContext, method: &str, params: Value) -> Value {
    let response = call(conn, ctx, method, params).await;
    assert!(response["error"].is_null(), "{method}: {response}");
    response["result"].clone()
}

#[tokio::test]
async fn projects_threads_and_board_over_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("app");
    std::fs::create_dir_all(&repo).unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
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
        .unwrap()
        .workspace
        .id;
    let brief = json!({
        "affectedRepos": [{ "repo": "app", "reason": "Cobra", "changes": ["Cobrar"] }],
        "summary": "Cobros.",
        "useCases": [
            { "title": "Cobra", "description": "Cobra bien", "edgeCase": false },
            { "title": "Falla", "description": "Avisa", "edgeCase": true }
        ],
        "acceptanceCriteria": [
            { "id": "AC-1", "statement": "Cobra", "verification": "manual" }
        ],
        "questions": []
    });
    let turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s".to_owned(),
        final_text: brief.to_string(),
        structured_output: Some(brief),
    })
    .unwrap();
    let fake = FakeProvider::from_jsonl_turns([turn]).with_id("fake");
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(fake)]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let conn = &mut Connection::default();
    ok(
        conn,
        &ctx,
        "handshake",
        json!({ "protocolVersion": PROTOCOL_VERSION }),
    )
    .await;

    let project = ok(
        conn,
        &ctx,
        "project.create",
        json!({ "workspaceId": workspace, "name": "Pagos", "goal": "Cobrar" }),
    )
    .await;
    let project_id = project["id"].clone();
    let updated = ok(
        conn,
        &ctx,
        "project.update",
        json!({ "projectId": project_id, "goal": "" }),
    )
    .await;
    assert_eq!(updated["name"], "Pagos");
    assert!(updated.get("goal").is_none());
    let listed = ok(
        conn,
        &ctx,
        "project.list",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(listed["projects"][0]["isGeneral"], true);
    assert_eq!(listed["projects"][1]["id"], project_id);
    let general_id = listed["projects"][0]["id"].clone();

    let thread = ok(
        conn,
        &ctx,
        "thread.create",
        json!({ "projectId": project_id, "provider": "fake", "permission": "read_only", "title": "Charla" }),
    )
    .await;
    assert_eq!(thread["projectId"], project_id);
    assert!(thread["chatId"].is_string());
    let empty = ok(
        conn,
        &ctx,
        "project.board",
        json!({ "projectId": project_id }),
    )
    .await;
    assert_eq!(empty["cards"], json!([]), "a conversation is not a card");

    let create = json!({ "threadId": thread["id"], "title": "Cobros", "description": "Cobrar" });
    let with_task = ok(conn, &ctx, "thread.create_task", create.clone()).await;
    assert_eq!(with_task["id"], thread["id"]);
    assert_eq!(with_task["title"], "Cobros");
    let second = call(conn, &ctx, "thread.create_task", create).await;
    assert_eq!(
        second["error"]["code"],
        json!(ErrorCode::InvalidState.code())
    );
    let both = call(
        conn,
        &ctx,
        "thread.create_task",
        json!({ "threadId": thread["id"], "projectId": project_id, "title": "x", "description": "x" }),
    )
    .await;
    assert_eq!(
        both["error"]["code"],
        json!(ErrorCode::InvalidParams.code())
    );

    // The brief waits for the user, so the task is still to do.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let card = loop {
        let board = ok(
            conn,
            &ctx,
            "project.board",
            json!({ "projectId": project_id }),
        )
        .await;
        if board["cards"][0]["waitingFor"] == "user" {
            break board["cards"][0].clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "last board: {board}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(card["column"], "todo");
    assert_eq!(card["threadId"], thread["id"]);

    let moved = ok(
        conn,
        &ctx,
        "thread.move",
        json!({ "threadId": thread["id"], "projectId": general_id }),
    )
    .await;
    assert_eq!(moved["projectId"], general_id);
    let threads = ok(
        conn,
        &ctx,
        "thread.list",
        json!({ "projectId": general_id }),
    )
    .await;
    assert_eq!(threads["threads"][0]["feature"]["title"], "Cobros");

    let deleted = ok(
        conn,
        &ctx,
        "project.delete",
        json!({ "projectId": project_id }),
    )
    .await;
    assert_eq!(deleted["movedThreads"], 0);
    let refused = call(
        conn,
        &ctx,
        "project.delete",
        json!({ "projectId": general_id }),
    )
    .await;
    assert_eq!(
        refused["error"]["code"],
        json!(ErrorCode::InvalidState.code())
    );
}
