#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use agents::{FakeProvider, ProviderRegistry};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::SecretRegistry;
use protocol::PROTOCOL_VERSION;
use serde_json::{Value, json};
use store::{NewWorkspace, Store};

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
async fn the_team_and_its_project_rules_over_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let workspace = store
        .create_workspace(NewWorkspace {
            name: "WS".to_owned(),
            root_path: None,
            repositories: vec![],
        })
        .await
        .unwrap()
        .workspace
        .id;
    let project = store.list_projects(&workspace).await.unwrap().remove(0).id;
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

    let team = ok(conn, &ctx, "team.list", json!({ "workspaceId": workspace })).await;
    let roles: Vec<&str> = team["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["pm", "tech_lead", "dev"]);

    let team = ok(
        conn,
        &ctx,
        "team.save_agent",
        json!({
            "workspaceId": workspace,
            "name": "Ana",
            "role": "dev",
            "specialty": "frontend",
            "rules": ["  Tests first  ", " "],
            "modelChain": [
                { "providerId": "codex", "modelId": "gpt-5" },
                { "providerId": "claude" }
            ]
        }),
    )
    .await;
    let ana = team["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["name"] == "Ana")
        .unwrap()
        .clone();
    assert_eq!(ana["rules"], json!(["Tests first"]));
    assert_eq!(ana["modelChain"][1], json!({ "providerId": "claude" }));

    let rules = ok(
        conn,
        &ctx,
        "project.agent_rules.set",
        json!({ "projectId": project, "agentId": ana["id"], "rules": ["Use pnpm"] }),
    )
    .await;
    assert_eq!(
        rules["rules"][ana["id"].as_str().unwrap()],
        json!(["Use pnpm"])
    );
    let read = ok(
        conn,
        &ctx,
        "project.agent_rules.get",
        json!({ "projectId": project }),
    )
    .await;
    assert_eq!(read, rules);

    let pm = team["agents"][0]["id"].clone();
    let refused = call(
        conn,
        &ctx,
        "team.delete_agent",
        json!({ "workspaceId": workspace, "agentId": pm }),
    )
    .await;
    assert!(!refused["error"].is_null(), "{refused}");

    let team = ok(
        conn,
        &ctx,
        "team.delete_agent",
        json!({ "workspaceId": workspace, "agentId": ana["id"] }),
    )
    .await;
    assert_eq!(team["agents"].as_array().unwrap().len(), 3);
    let read = ok(
        conn,
        &ctx,
        "project.agent_rules.get",
        json!({ "projectId": project }),
    )
    .await;
    assert_eq!(read["rules"], json!({}));
}
