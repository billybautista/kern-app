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

#[tokio::test]
async fn f12c_review_manual_and_report_rpc_methods_and_task_respond_guards() {
    let dir = tempfile::tempdir().unwrap();
    let repo_path = init_temp_repo(dir.path(), "app");
    let bare = dir.path().join("app.git");
    std::fs::create_dir_all(&bare).unwrap();
    let run = |cwd: &Path, args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    run(&bare, &["init", "--bare", "-b", "main"]);
    run(
        &repo_path,
        &["remote", "add", "origin", bare.to_str().unwrap()],
    );
    run(&repo_path, &["push", "-u", "origin", "main"]);

    let store = Store::open(&dir.path().join("kern.db")).await.unwrap();
    let events = EventBus::new();
    let ws = store
        .create_workspace(NewWorkspace {
            name: "F12c RPC WS".to_owned(),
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

    let brief_val = json!({
        "affectedRepos": [{"repo": "app", "reason": "Main", "changes": ["Add file"]}],
        "summary": "Brief for RPC test",
        "useCases": [
            {"title": "Main", "description": "Works", "edgeCase": false},
            {"title": "Empty", "description": "Rejects", "edgeCase": true}
        ],
        "acceptanceCriteria": [
            {"id": "AC-1", "statement": "Manual smoke passes", "verification": "manual"}
        ],
        "questions": []
    });
    let setter_turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-setter".to_owned(),
        final_text: brief_val.to_string(),
        structured_output: Some(brief_val),
    })
    .unwrap();
    let dev_turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-dev".to_owned(),
        final_text: json!({"summary": "ok"}).to_string(),
        structured_output: Some(json!({"summary": "ok"})),
    })
    .unwrap();
    let rev_turn = serde_json::to_string(&AgentEvent::TurnCompleted {
        session_id: "s-rev".to_owned(),
        final_text: json!({"findings": []}).to_string(),
        structured_output: Some(json!({"findings": []})),
    })
    .unwrap();
    let fake = FakeProvider::from_jsonl_turns([
        setter_turn,
        dev_turn.clone(),
        rev_turn.clone(),
        dev_turn,
        rev_turn,
    ])
    .with_id("fake");
    fake.share_turns_across_sessions();

    let gh_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("git")
        .join("tests")
        .join("fixtures")
        .join("fake-gh.sh");
    let gh_state = dir.path().join("gh-state");
    let git_cfg = git::GitConfig::new(dir.path().join("worktrees"))
        .with_gh_bin(gh_bin)
        .with_env_policy(kern_core::EnvPolicy::with_allowed(["FAKE_GH_STATE_DIR"]))
        .with_extra_env("FAKE_GH_STATE_DIR", gh_state.to_string_lossy().into_owned());

    let ctx = RpcContext::new(
        ServerInfo {
            data_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
        },
        store.clone(),
        events,
        SecretRegistry::new(),
        ProviderRegistry::new(vec![Arc::new(fake)]),
        git_cfg,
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
                "title": "F12c RPC",
                "description": "End to end RPC check"
            }
        }),
    )
    .await;
    let feature_id = created["result"]["id"].as_str().unwrap().to_owned();

    // Wait for brief v1, approve, apply a review+manual workflow (without kern:checks which uses DefaultKernStepRunner).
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
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let approved = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "feature.brief_approve",
            "params": { "featureId": feature_id, "version": 1 }
        }),
    )
    .await;
    assert!(approved["error"].is_null(), "approve failed: {approved}");

    let rpc_wf = r#"name: RPC Review Manual
description: Tests findings, manual verification and report RPCs.
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief
    deliverable: brief
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Code
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: fake
    permissions: read
    responsibility: Review
    deliverable: review
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: reviewer
    agent: reviewer
  - id: manual_verification
    kern: manual_verification
"#;
    let applied = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "feature.apply_workflow",
            "params": { "featureId": feature_id, "yaml": rpc_wf }
        }),
    )
    .await;
    assert!(applied["error"].is_null(), "apply failed: {applied}");

    let started = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "feature.start",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert!(started["error"].is_null(), "start failed: {started}");

    // Wait for manual:1 task.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let manual_task = loop {
        if let Some(task) = store
            .find_task_by_logical_key(&feature_id, "manual:1")
            .await
            .unwrap()
        {
            break task;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for manual:1"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    // feature.findings & feature.report work over RPC.
    let findings = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "feature.findings",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert_eq!(findings["result"]["featureId"], json!(feature_id));
    assert_eq!(findings["result"]["findings"], json!([]));

    // Stale revision on feature.confirm_manual -> INVALID_STATE.
    let stale = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "feature.confirm_manual",
            "params": { "featureId": feature_id, "revision": 99 }
        }),
    )
    .await;
    assert_eq!(
        stale["error"]["code"],
        json!(ErrorCode::InvalidState.code())
    );

    // Invalid option on task.respond for manual_verification -> INVALID_STATE guard!
    let bad_opt = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "task.respond",
            "params": { "id": manual_task.id, "selectedOption": "bogus" }
        }),
    )
    .await;
    assert_eq!(
        bad_opt["error"]["code"],
        json!(ErrorCode::InvalidState.code())
    );

    // feature.request_change moves to revision 2 without incrementing cycles.
    let changed = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "feature.request_change",
            "params": { "featureId": feature_id, "revision": 1, "description": "Ajustar texto" }
        }),
    )
    .await;
    assert!(
        changed["error"].is_null(),
        "request_change failed: {changed}"
    );
    assert_eq!(changed["result"]["deliveryRevision"], json!(2));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let manual_task_2 = loop {
        if let Some(task) = store
            .find_task_by_logical_key(&feature_id, "manual:2")
            .await
            .unwrap()
        {
            break task;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for manual:2"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    // Confirm via task.respond -> routes through confirm_manual and completes!
    let confirmed = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "task.respond",
            "params": { "id": manual_task_2.id, "selectedOption": "confirm" }
        }),
    )
    .await;
    assert!(
        confirmed["error"].is_null(),
        "task.respond confirm failed: {confirmed}"
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let feat = send_rpc(
            &mut conn,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "feature.get",
                "params": { "featureId": feature_id }
            }),
        )
        .await;
        if feat["result"]["status"] == json!("completed") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "feature did not complete: {feat}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let report = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "feature.report",
            "params": { "featureId": feature_id }
        }),
    )
    .await;
    assert!(report["error"].is_null(), "report failed: {report}");
    assert_eq!(report["result"]["status"], json!("completed"));
    assert_eq!(report["result"]["cycles"], json!(0));
    assert_eq!(report["result"]["deliveryRevision"], json!(2));

    // feature.reopen reopens completed feature into revision 3; stale reject on rev 1 fails.
    let reopened = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "feature.reopen",
            "params": { "featureId": feature_id, "revision": 2, "reason": "Reabrir para ajuste" }
        }),
    )
    .await;
    assert!(reopened["error"].is_null(), "reopen failed: {reopened}");
    assert_eq!(reopened["result"]["status"], json!("running"));
    assert_eq!(reopened["result"]["deliveryRevision"], json!(3));

    let stale_reject = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "feature.reject_criterion",
            "params": { "featureId": feature_id, "revision": 1, "criterionId": "AC-1", "reason": "old" }
        }),
    )
    .await;
    assert_eq!(
        stale_reject["error"]["code"],
        json!(ErrorCode::InvalidState.code())
    );
}

#[tokio::test]
async fn legacy_manual_task_survives_schema_upgrade_and_can_be_answered_over_rpc() {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("kern.db");
    let migration_dir = dir.path().join("previous-migrations");
    std::fs::create_dir(&migration_dir).unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../store/migrations");
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|name| name.split('_').next())
            .and_then(|prefix| prefix.parse::<u32>().ok())
            .is_some_and(|version| version <= 7)
        {
            std::fs::copy(entry.path(), migration_dir.join(name)).unwrap();
        }
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    sqlx::migrate::Migrator::new(migration_dir.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(r#"
        INSERT INTO workspaces (id, name, next_feature_seq, created_at, updated_at)
        VALUES ('ws', 'Old workspace', 2, '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z');
        INSERT INTO features (id, workspace_id, readable_id, title, description, status, current_step,
                              created_at, updated_at, workflow_started_at)
        VALUES ('feature', 'ws', 'FEAT-001', 'Waiting', 'Manual verification', 'waiting_for_user',
                'manual_smoke', '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z');
        INSERT INTO feature_briefs (id, feature_id, version, brief_json, created_at, approved_at)
        VALUES ('brief', 'feature', 1, '{}', '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z');
        INSERT INTO feature_steps (id, feature_id, step_index, step_id, cycle, status, started_at)
        VALUES ('manual-run', 'feature', 2, 'manual_smoke', 1, 'running', '2024-01-01T00:00:00Z');
        INSERT INTO human_tasks (id, feature_id, step, logical_key, kind, title, instructions_md,
                                 options_json, expected_response, status, created_at)
        VALUES ('legacy-task', 'feature', 'manual_smoke', 'manual:manual_smoke:1', 'manual_verification',
                'Manual check', 'Verify the feature.',
                '[{"id":"approve","label":"Verificado"},{"id":"reject","label":"Reportar problema"}]',
                'Confirm the outcome', 'pending', '2024-01-01T00:00:00Z');
        PRAGMA user_version = 7;
    "#).execute(&pool).await.unwrap();
    let yaml = r#"name: Legacy manual
description: Manual task on an older schema
repos: [app]
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief
    deliverable: brief
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: manual_smoke
    kern: manual_verification
"#;
    let workflow = engine::parse_workflow_yaml(yaml).unwrap().workflow;
    sqlx::query(
        "INSERT INTO feature_workflows (feature_id, name, source, yaml, model_json, applied_at)
                 VALUES ('feature', 'Legacy manual', 'custom', ?, ?, '2024-01-01T00:00:00Z')",
    )
    .bind(yaml)
    .bind(serde_json::to_string(&workflow).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let store = Store::open(&db).await.unwrap();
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
    assert_eq!(
        ctx.engine.resume_all_on_startup().await.unwrap(),
        vec!["feature"]
    );
    let mut conn = handshaken(&ctx).await;
    let response = send_rpc(
        &mut conn,
        &ctx,
        &json!({
            "jsonrpc": "2.0", "id": 1, "method": "task.respond",
            "params": {"id": "legacy-task", "selectedOption": "approve"}
        }),
    )
    .await;
    assert_eq!(
        response["result"]["task"]["id"], "legacy-task",
        "{response}"
    );
    assert_eq!(
        response["result"]["task"]["status"], "resolved",
        "{response}"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while store.get_feature("feature").await.unwrap().status != "completed" {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(store.count_human_tasks("feature").await.unwrap(), 1);
}
