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

    // The project keeps its workflow until a valid one replaces it.
    let yaml = include_str!("../../../templates/corto.yaml");
    let configure = json!({ "projectId": project_id, "workflowYaml": yaml });
    assert_eq!(
        ok(conn, &ctx, "project.update", configure).await["workflowYaml"],
        yaml
    );
    // Without the delivery approval a commit would need no one's permission.
    let unsafe_yaml = yaml.replace("  - id: delivery_approval\n    approval: delivery\n", "");
    assert_ne!(unsafe_yaml, yaml);
    let rejected = call(
        conn,
        &ctx,
        "project.update",
        json!({ "projectId": project_id, "name": "No", "workflowYaml": unsafe_yaml }),
    )
    .await;
    assert_eq!(
        rejected["error"]["code"],
        ErrorCode::WorkflowInvalid as i32,
        "{rejected}"
    );
    assert!(rejected["error"]["data"]["errors"].is_array(), "{rejected}");
    let kept = ok(
        conn,
        &ctx,
        "project.update",
        json!({ "projectId": project_id }),
    )
    .await;
    assert_eq!(kept["name"], "Pagos");
    assert_eq!(kept["workflowYaml"], yaml);
    let cleared = ok(
        conn,
        &ctx,
        "project.update",
        json!({ "projectId": project_id, "workflowYaml": "" }),
    )
    .await;
    assert!(cleared.get("workflowYaml").is_none());
    let unknown = call(
        conn,
        &ctx,
        "feature.set_size",
        json!({ "featureId": "nope", "briefVersion": 1, "size": "small" }),
    )
    .await;
    assert_eq!(
        unknown["error"]["code"],
        ErrorCode::NotFound as i32,
        "{unknown}"
    );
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
        "thread.board",
        json!({ "threadId": thread["id"] }),
    )
    .await;
    assert_eq!(empty["cards"], json!([]), "a conversation is not a card");

    let create = json!({ "threadId": thread["id"], "title": "Cobros", "description": "Cobrar" });
    let created = ok(conn, &ctx, "thread.create_task", create).await;
    assert_eq!(created["thread"]["id"], thread["id"]);
    assert_eq!(created["thread"]["title"], "Charla");
    assert_eq!(created["thread"]["features"][0]["id"], created["featureId"]);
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

    // The brief waits for the user, so the task is still being planned.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let card = loop {
        let board = ok(
            conn,
            &ctx,
            "thread.board",
            json!({ "threadId": thread["id"] }),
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
    assert_eq!(card["column"], "backlog");
    assert_eq!(card["threadId"], thread["id"]);

    let second = ok(
        conn,
        &ctx,
        "thread.create_task",
        json!({ "threadId": thread["id"], "title": "Avisos", "description": "Avisar" }),
    )
    .await;
    let other = ok(
        conn,
        &ctx,
        "thread.create_task",
        json!({ "projectId": project_id, "title": "Suelta", "description": "x" }),
    )
    .await;
    assert_ne!(other["thread"]["id"], thread["id"]);
    let board = ok(
        conn,
        &ctx,
        "thread.board",
        json!({ "threadId": thread["id"] }),
    )
    .await;
    let cards: Vec<_> = board["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|card| card["feature"]["id"].clone())
        .collect();
    assert_eq!(
        cards,
        [created["featureId"].clone(), second["featureId"].clone()],
        "only the tasks of this thread, in order"
    );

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
    assert_eq!(threads["threads"][0]["features"][0]["title"], "Cobros");

    let deleted = ok(
        conn,
        &ctx,
        "project.delete",
        json!({ "projectId": project_id }),
    )
    .await;
    assert_eq!(deleted["movedThreads"], 1);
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

#[tokio::test]
async fn a_project_only_offers_its_own_repositories() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["api", "web", "nuevo"] {
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
    }
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let repo = |name: &str| NewRepository {
        name: name.to_owned(),
        path: dir.path().join(name).to_string_lossy().into_owned(),
        stack: RepoStack::Rust,
        package_manager: None,
        commands: RepoCommands::default(),
        port: None,
        env_files: vec![],
    };
    let created = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
            root_path: None,
            repositories: vec![repo("api"), repo("web")],
        })
        .await
        .unwrap();
    let workspace = created.workspace.id;
    let (api, web) = (&created.repositories[0].id, &created.repositories[1].id);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(
            FakeProvider::from_jsonl_turns([String::new()]).with_id("fake"),
        )]),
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
        json!({ "workspaceId": workspace, "name": "Panel", "repoIds": [web] }),
    )
    .await;
    assert_eq!(project["repoIds"], json!([web]));
    let chat = |repo_id: &str| {
        json!({ "projectId": project["id"], "repoId": repo_id, "provider": "fake",
                "permission": "read_only", "title": "Charla" })
    };
    let refused = call(conn, &ctx, "thread.create", chat(api)).await;
    assert_eq!(
        refused["error"]["code"],
        json!(ErrorCode::InvalidParams.code())
    );
    ok(conn, &ctx, "thread.create", chat(web)).await;

    let added = ok(
        conn,
        &ctx,
        "repo.add",
        json!({ "workspaceId": workspace, "projectId": project["id"],
                "path": dir.path().join("nuevo").to_string_lossy() }),
    )
    .await;
    let listed = ok(
        conn,
        &ctx,
        "project.list",
        json!({ "workspaceId": workspace }),
    )
    .await;
    assert_eq!(
        listed["projects"][0]["repoIds"],
        json!([api, web]),
        "the new repository is not in General"
    );
    assert_eq!(listed["projects"][1]["repoIds"], json!([added["id"], web]));

    let updated = ok(
        conn,
        &ctx,
        "project.update",
        json!({ "projectId": project["id"], "repoIds": [api] }),
    )
    .await;
    assert_eq!(updated["repoIds"], json!([api]));
    assert_eq!(updated["name"], "Panel");
}

#[tokio::test]
async fn a_session_keeps_versions_of_its_backlog_and_its_waves() {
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
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        EventBus::new(),
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(
            FakeProvider::from_jsonl_turns(Vec::<String>::new()).with_id("fake"),
        )]),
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
        json!({ "workspaceId": workspace, "name": "Tienda" }),
    )
    .await;
    let thread = ok(
        conn,
        &ctx,
        "thread.create",
        json!({ "projectId": project["id"], "provider": "fake",
                "permission": "read_only", "title": "Charla" }),
    )
    .await["id"]
        .clone();
    let item = |key: &str, depends_on: &[&str], path: &str, repo: &str| {
        json!({ "key": key, "title": key, "summary": "s", "size": "normal",
                "dependsOn": depends_on, "zones": [{ "repo": repo, "paths": [path] }] })
    };

    let empty = ok(conn, &ctx, "thread.backlog", json!({ "threadId": thread })).await;
    assert!(empty["backlog"].is_null());

    for broken in [
        vec![item("a", &["b"], "a", "app"), item("b", &["a"], "b", "app")],
        vec![item("a", &["nada"], "a", "app")],
        vec![item("a", &[], "a", "otro")],
    ] {
        let refused = call(
            conn,
            &ctx,
            "thread.backlog_save",
            json!({ "threadId": thread, "items": broken }),
        )
        .await;
        assert_eq!(
            refused["error"]["code"],
            json!(ErrorCode::InvalidParams.code()),
            "{refused}"
        );
    }

    let items = vec![
        item("api", &[], "api", "app"),
        item("web", &[], "web", "app"),
        item("e2e", &["api", "web"], "e2e", "app"),
    ];
    for version in [1, 2] {
        let saved = ok(
            conn,
            &ctx,
            "thread.backlog_save",
            json!({ "threadId": thread, "items": items }),
        )
        .await;
        assert_eq!(saved["version"], json!(version));
    }
    let read = ok(conn, &ctx, "thread.backlog", json!({ "threadId": thread })).await;
    assert_eq!(read["backlog"]["version"], json!(2));
    assert_eq!(
        read["backlog"]["items"][2]["dependsOn"],
        json!(["api", "web"])
    );

    let waves = ok(conn, &ctx, "thread.waves", json!({ "threadId": thread })).await;
    assert_eq!(waves["waves"], json!([["api", "web"], ["e2e"]]));
    assert_eq!(waves["criticalPath"], json!(["api", "e2e"]));
}
