#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use agents::{
    AgentProvider, CodexProvider, PermissionMode, SessionRequest, build_codex_thread_config,
};
use kern_core::EnvPolicy;
use serde_json::Value;

fn fake_codex_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-codex.sh")
}

fn find_rpc_request(rpc_log: &str, method: &str) -> Value {
    rpc_log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|v| v.get("method").and_then(Value::as_str) == Some(method))
        .unwrap_or_else(|| panic!("missing JSON-RPC '{method}' in log: {rpc_log}"))
}

#[tokio::test]
async fn codex_isolation_enforces_sandbox_env_policy_and_honest_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();

    let provider = CodexProvider::with_binary(fake_codex_binary());

    // Honest capabilities: full live session + token usage, cost = false.
    let caps = provider.capabilities();
    assert!(caps.live_session);
    assert!(caps.resume);
    assert!(caps.structured_output);
    assert!(caps.steer);
    assert!(caps.interrupt);
    assert!(caps.interactive_permissions);
    assert!(caps.token_usage);
    assert!(!caps.cost);

    // 1. ReadOnly role with custom EnvPolicy and attempted KERND_TOKEN smuggling.
    let mut ro_req = SessionRequest::new("reviewer", &worktree);
    ro_req.permission_mode = PermissionMode::ReadOnly;
    ro_req.writable_roots = vec![worktree.clone()]; // must be ignored in ReadOnly
    ro_req.env_policy = EnvPolicy::with_allowed(["FAKE_CODEX_LOG_DIR", "CUSTOM_ALLOWED"]);
    ro_req.env_overrides.insert(
        "FAKE_CODEX_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    ro_req
        .env_overrides
        .insert("CUSTOM_ALLOWED".to_owned(), "ok".to_owned());
    ro_req.env_overrides.insert(
        "KERND_TOKEN".to_owned(),
        ["tok_", "codex_must_not_", "leak_01"].concat(),
    );
    ro_req
        .env_overrides
        .insert("UNLISTED_VAR".to_owned(), "blocked".to_owned());

    let ro_plan = build_codex_thread_config(&ro_req);
    assert_eq!(ro_plan.sandbox, "read-only");
    assert!(ro_plan.writable_roots.is_empty());
    assert_eq!(ro_plan.sandbox_policy["type"], "readOnly");
    assert!(ro_plan.sandbox_policy.get("writableRoots").is_none());

    let ro_handle = provider.open_session(ro_req).await.unwrap();
    let ro_rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    let ro_thread_start = find_rpc_request(&ro_rpc_log, "thread/start");
    let ro_params = &ro_thread_start["params"];
    assert_eq!(ro_params["sandbox"], "read-only");
    assert_eq!(ro_params["approvalPolicy"], "on-request");
    assert!(ro_params["config"].get("sandbox_workspace_write").is_none());

    let ro_shell_env = &ro_params["config"]["shell_environment_policy"];
    assert_eq!(ro_shell_env["inherit"], "none");
    let ro_include: Vec<&str> = ro_shell_env["include_only"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(ro_include.contains(&"PATH"));
    assert!(ro_include.contains(&"CUSTOM_ALLOWED"));
    assert!(!ro_include.contains(&"KERND_TOKEN"));
    assert!(!ro_include.contains(&"UNLISTED_VAR"));
    assert_eq!(ro_shell_env["set"]["CUSTOM_ALLOWED"], "ok");
    assert!(ro_shell_env["set"].get("KERND_TOKEN").is_none());
    assert!(ro_shell_env["set"].get("UNLISTED_VAR").is_none());

    let ro_env = std::fs::read_to_string(log_dir.join("call_1.env")).unwrap();
    assert!(!ro_env.contains("KERND_TOKEN="), "env: {ro_env}");
    assert!(!ro_env.contains("UNLISTED_VAR="), "env: {ro_env}");

    provider.close(ro_handle).await.unwrap();

    // 2. WorkspaceWrite role rooted at worktree with networkAccess: false.
    let mut rw_req = SessionRequest::new("developer", &worktree);
    rw_req.permission_mode = PermissionMode::WorkspaceWrite;
    rw_req.writable_roots = vec![worktree.clone()];
    rw_req.env_policy = EnvPolicy::with_allowed(["FAKE_CODEX_LOG_DIR", "CARGO_TERM_COLOR"]);
    rw_req.env_overrides.insert(
        "FAKE_CODEX_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    rw_req
        .env_overrides
        .insert("CARGO_TERM_COLOR".to_owned(), "never".to_owned());
    rw_req.env_overrides.insert(
        "KERND_TOKEN".to_owned(),
        ["tok_", "codex_write_must_not_", "leak_02"].concat(),
    );

    let rw_plan = build_codex_thread_config(&rw_req);
    assert_eq!(rw_plan.sandbox, "workspace-write");
    assert_eq!(rw_plan.writable_roots, vec![worktree.clone()]);
    assert_eq!(rw_plan.sandbox_policy["type"], "workspaceWrite");
    assert_eq!(rw_plan.sandbox_policy["networkAccess"], false);

    let rw_handle = provider.open_session(rw_req).await.unwrap();
    let rw_rpc_log = std::fs::read_to_string(log_dir.join("call_2.rpc")).unwrap();
    let rw_thread_start = find_rpc_request(&rw_rpc_log, "thread/start");
    let rw_params = &rw_thread_start["params"];
    assert_eq!(rw_params["sandbox"], "workspace-write");
    assert_eq!(
        rw_params["config"]["sandbox_workspace_write"]["network_access"],
        false
    );
    let roots: Vec<&str> = rw_params["config"]["sandbox_workspace_write"]["writable_roots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(roots, vec![worktree.to_string_lossy().as_ref()]);

    let rw_shell_env = &rw_params["config"]["shell_environment_policy"];
    assert_eq!(rw_shell_env["inherit"], "none");
    let rw_include: Vec<&str> = rw_shell_env["include_only"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(rw_include.contains(&"CARGO_TERM_COLOR"));
    assert!(!rw_include.contains(&"KERND_TOKEN"));
    assert!(rw_shell_env["set"].get("KERND_TOKEN").is_none());

    provider.close(rw_handle).await.unwrap();
}
