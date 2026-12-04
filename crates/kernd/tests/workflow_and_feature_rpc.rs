#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use agents::{AgentEvent, FakeProvider, ProviderRegistry};
use kernd::events::EventBus;
use kernd::rpc::{Connection, Outcome, RpcContext, ServerInfo};
use kernd::secrets::SecretRegistry;
use protocol::{ErrorCode, PROTOCOL_VERSION, ServerNotification, Topic};
use serde_json::{Value, json};
use store::{NewRepository, NewWorkspace, RepoCommands, RepoStack, Store};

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
        assert!(out.status.success());
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.name", "RPC Test"]);
    run(&["config", "user.email", "rpc@kern.local"]);
    std::fs::write(repo.join("README.md"), "# app\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "init"]);
    repo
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

const VALID_CUSTOM_WORKFLOW: &str = "\
name: Custom Repo Flow
description: Investigacion rapida sobre app.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: investigator
    name: Investigator
    provider: fake
    permissions: read
    responsibility: Investigate code
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: investigator
    agent: investigator
";

#[tokio::test]
async fn workflow_rpc_templates_validate_and_save_template() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "WF WS".to_owned(),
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

    let fake = FakeProvider::from_jsonl_str("").with_id("fake");
    let providers = ProviderRegistry::new(vec![Arc::new(fake)]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store,
        EventBus::new(),
        SecretRegistry::new(),
        providers,
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;

    // 1. workflow.templates lists all 5 built-ins.
    let templates = send_rpc(
        &mut conn,
        &ctx,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "workflow.templates", "params": {} }),
    )
    .await;
    let ids: Vec<&str> = templates["result"]["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    for expected in [
        "completo",
        "solo-back",
        "solo-front",
        "hotfix",
        "investigar",
    ] {
        assert!(
            ids.contains(&expected),
            "missing builtin template {expected}"
        );
    }

    // 2. workflow.validate passes valid YAML with workspace context.
    let ok_val = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "workflow.validate",
            "params": { "yaml": VALID_CUSTOM_WORKFLOW, "workspaceId": ws.workspace.id }
        }),
    )
    .await;
    assert_eq!(ok_val["result"]["valid"], json!(true));
    assert_eq!(
        ok_val["result"]["summary"]["name"],
        json!("Custom Repo Flow")
    );

    // 3. workflow.validate rejects locked guarantee with line, column, field, code.
    let bad_yaml = format!("worktree: false\n{VALID_CUSTOM_WORKFLOW}");
    let bad_val = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "workflow.validate",
            "params": { "yaml": bad_yaml }
        }),
    )
    .await;
    assert_eq!(bad_val["result"]["valid"], json!(false));
    let errs = bad_val["result"]["errors"].as_array().unwrap();
    assert!(
        errs.iter()
            .any(|e| e["code"] == json!("guarantee_locked") && e["line"] == json!(1))
    );

    // 4. workflow.save_template rejects path traversal without writing anything.
    let traversal = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "workflow.save_template",
            "params": { "repoId": repo_id, "name": "../escape", "yaml": VALID_CUSTOM_WORKFLOW }
        }),
    )
    .await;
    assert_eq!(
        traversal["error"]["code"],
        json!(ErrorCode::InvalidParams.code())
    );
    assert!(!repo_path.join(".kern").exists());

    // 5. workflow.save_template rejects invalid YAML without writing anything.
    let invalid_save = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "workflow.save_template",
            "params": { "repoId": repo_id, "name": "broken", "yaml": bad_yaml }
        }),
    )
    .await;
    assert_eq!(
        invalid_save["error"]["code"],
        json!(ErrorCode::WorkflowInvalid.code())
    );
    assert!(invalid_save["error"]["data"]["errors"].is_array());
    assert!(!repo_path.join(".kern/workflows/broken.yaml").exists());

    // 6. workflow.save_template writes valid YAML into `<repo>/.kern/workflows/<slug>.yaml`.
    let saved = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "workflow.save_template",
            "params": { "repoId": repo_id, "name": "mi-flujo", "yaml": VALID_CUSTOM_WORKFLOW }
        }),
    )
    .await;
    assert_eq!(saved["result"]["id"], json!("mi-flujo"));
    assert_eq!(saved["result"]["source"], json!("repo"));
    assert_eq!(saved["result"]["repoId"], json!(repo_id));
    assert!(repo_path.join(".kern/workflows/mi-flujo.yaml").is_file());

    // Appears in workflow.templates with source=repo.
    let after = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "workflow.templates",
            "params": { "repoId": repo_id }
        }),
    )
    .await;
    assert!(
        after["result"]["templates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == json!("mi-flujo") && t["source"] == json!("repo"))
    );

    // Second save without overwrite fails with AlreadyExists; with overwrite=true succeeds.
    let dup = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "workflow.save_template",
            "params": { "repoId": repo_id, "name": "mi-flujo", "yaml": VALID_CUSTOM_WORKFLOW }
        }),
    )
    .await;
    assert_eq!(dup["error"]["code"], json!(ErrorCode::AlreadyExists.code()));

    let overwritten = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "workflow.save_template",
            "params": {
                "repoId": repo_id,
                "name": "mi-flujo",
                "yaml": VALID_CUSTOM_WORKFLOW,
                "overwrite": true
            }
        }),
    )
    .await;
    assert!(overwritten["error"].is_null());
}

#[tokio::test]
async fn feature_rpc_lifecycle_brief_and_notifications() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let events = EventBus::new();

    let ws = store
        .create_workspace(NewWorkspace {
            name: "Feature RPC WS".to_owned(),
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

    let brief_json = json!({
        "affectedRepos": [
            { "repo": "app", "reason": "Main repo", "changes": ["Investigate module"] }
        ],
        "summary": "Investigates module behavior.",
        "useCases": [
            { "title": "Inspect", "description": "Inspects code safely", "edgeCase": false },
            { "title": "Missing module", "description": "Reports that the module is absent", "edgeCase": true }
        ],
        "acceptanceCriteria": [
            { "id": "AC-1", "statement": "Answer delivered", "verification": "manual" }
        ],
        "questions": []
    });
    let setter_turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-setter".to_owned(),
        final_text: brief_json.to_string(),
        structured_output: Some(brief_json),
    })
    .unwrap();
    let answer_turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-inv".to_owned(),
        final_text: "Everything looks solid.".to_owned(),
        structured_output: None,
    })
    .unwrap();

    // `fake` is resolved automatically by Setter and by the custom workflow.
    let fake = FakeProvider::from_jsonl_turns([setter_turn, answer_turn]).with_id("fake");
    let providers = ProviderRegistry::new(vec![Arc::new(fake)]);
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        events.clone(),
        SecretRegistry::new(),
        providers,
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;
    let mut bus_rx = events.subscribe();

    let created = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "feature.create",
            "params": {
                "workspaceId": ws.workspace.id,
                "title": "Investigate RPC",
                "description": "End-to-end RPC check"
            }
        }),
    )
    .await;
    let feature_id = created["result"]["id"].as_str().unwrap().to_owned();

    // Wait for Setter to create brief v1.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if store
            .find_pending_task(&feature_id, "brief")
            .await
            .unwrap()
            .is_some()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for brief"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let brief = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "feature.brief",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert_eq!(brief["result"]["version"], json!(1));

    let versions = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "feature.brief_versions",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert_eq!(versions["result"]["versions"].as_array().unwrap().len(), 1);

    let approved = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "feature.brief_approve",
            "params": { "featureId": feature_id, "version": 1 }
        }),
    )
    .await;
    assert!(approved["result"]["approvedAt"].is_string());

    let applied = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "feature.apply_workflow",
            "params": { "featureId": feature_id, "yaml": VALID_CUSTOM_WORKFLOW }
        }),
    )
    .await;
    assert_eq!(
        applied["result"]["workflow"]["name"],
        json!("Custom Repo Flow")
    );

    let started = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "feature.start",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert!(started["error"].is_null());

    // Wait for completion.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = send_rpc(
            &mut conn,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "feature.get",
                "params": { "featureId": feature_id }
            }),
        )
        .await;
        if detail["result"]["status"] == json!("completed") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for completed, last detail: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let listed = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "feature.list",
            "params": { "workspaceId": ws.workspace.id }
        }),
    )
    .await;
    assert_eq!(listed["result"]["features"].as_array().unwrap().len(), 1);

    // Verify feature:<id> received both feature.event and feature.updated notifications.
    let topic = Topic::Feature(feature_id);
    let mut saw_event = false;
    let mut saw_updated = false;
    while let Ok(published) = bus_rx.try_recv() {
        if published.topics.contains(&topic) {
            match published.notification {
                ServerNotification::FeatureEvent(_) => saw_event = true,
                ServerNotification::FeatureUpdated(_) => saw_updated = true,
                _ => {}
            }
        }
    }
    assert!(saw_event, "expected feature.event on feature:<id>");
    assert!(saw_updated, "expected feature.updated on feature:<id>");
}

#[tokio::test]
async fn answering_brief_questions_over_rpc_publishes_a_new_brief_version() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let events = EventBus::new();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "Brief questions RPC".to_owned(),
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

    let brief = |summary: &str, questions: Value| {
        json!({
            "affectedRepos": [
                { "repo": "app", "reason": "Main repo", "changes": ["Add /status"] }
            ],
            "summary": summary,
            "useCases": [
                { "title": "Status", "description": "Reads the status", "edgeCase": false },
                { "title": "Down", "description": "Reports a failing dependency", "edgeCase": true }
            ],
            "acceptanceCriteria": [
                { "id": "AC-1", "statement": "Status answers", "verification": "manual" }
            ],
            "questions": questions
        })
    };
    let turn = |value: Value| {
        serde_json::to_string(&AgentEvent::TurnCompleted {
            session_id: "s-setter".to_owned(),
            final_text: value.to_string(),
            structured_output: Some(value),
        })
        .unwrap()
    };
    let first = turn(brief(
        "Adds a status endpoint.",
        json!([{
            "id": "q1",
            "question": "Should /status be public?",
            "why": "Decides the middleware",
            "options": ["public", "authenticated"]
        }]),
    ));
    let second = turn(brief("Adds a public status endpoint.", json!([])));
    let fake = FakeProvider::from_jsonl_turns([first, second]).with_id("fake");
    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        events,
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(fake)]),
        git::GitConfig::new(dir.path().join("worktrees")),
    );
    let mut conn = handshaken(&ctx).await;

    let created = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "feature.create",
            "params": {
                "workspaceId": ws.workspace.id,
                "title": "Status endpoint",
                "description": "Answering the Setter must produce brief v2"
            }
        }),
    )
    .await;
    let feature_id = created["result"]["id"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let question = loop {
        if let Some(task) = store
            .find_pending_task(&feature_id, "brief_questions")
            .await
            .unwrap()
        {
            break task;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for the brief questions task"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let answered = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "task.respond",
            "params": { "id": question.id, "text": "Public" }
        }),
    )
    .await;
    assert!(
        answered["error"].is_null(),
        "task.respond failed: {answered}"
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let brief = send_rpc(
            &mut conn,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "feature.brief",
                "params": { "featureId": feature_id }
            }),
        )
        .await;
        if brief["result"]["version"] == json!(2) {
            assert!(
                brief["result"]["brief"]["summary"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("public"),
                "brief v2 should use the answer: {brief}"
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "answering the questions did not publish brief v2: {brief}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
