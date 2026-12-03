#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use agents::{
    AgentError, AgentProvider, AgentRequestDecision, AgentRequestResponse, CursorProvider,
    PermissionMode, SessionRequest, TurnInput,
};
use kern_core::EnvPolicy;
use serde_json::Value;

fn fake_cursor_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-cursor-agent.sh")
}

fn read_argv_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn cursor_isolation_capabilities_are_honest_and_unsupported_methods_error() {
    let dir = tempfile::tempdir().unwrap();
    let provider = CursorProvider::with_binary(fake_cursor_binary());

    let caps = provider.capabilities();
    assert!(!caps.live_session);
    assert!(caps.resume);
    assert!(caps.structured_output);
    assert!(!caps.steer);
    assert!(caps.interrupt);
    assert!(!caps.interactive_permissions);

    let handle = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();

    let steer_err = provider
        .steer_turn(&handle, "change direction".to_owned())
        .await
        .unwrap_err();
    assert!(
        matches!(
            steer_err,
            AgentError::UnsupportedCapability {
                capability: "steer",
                ..
            }
        ),
        "unexpected steer error: {steer_err:?}"
    );

    let respond_err = provider
        .respond_to_request(
            &handle,
            AgentRequestResponse {
                request_id: "req-1".to_owned(),
                decision: AgentRequestDecision::Approve,
                text: None,
                payload: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            respond_err,
            AgentError::UnsupportedCapability {
                capability: "interactive_permissions",
                ..
            }
        ),
        "unexpected respond error: {respond_err:?}"
    );
}

#[tokio::test]
async fn cursor_isolation_read_only_and_write_roles_enforce_args_config_dir_and_env() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    let worktree = dir.path().join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();

    let provider = CursorProvider::with_binary(fake_cursor_binary());

    // 1. Read-only role.
    let mut ro_req = SessionRequest::new("reviewer", &worktree);
    ro_req.permission_mode = PermissionMode::ReadOnly;
    ro_req.model = Some("sonnet-4".to_owned());
    ro_req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    ro_req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    // Attempt to smuggle an unlisted variable via env_overrides: EnvPolicy must block it.
    ro_req.env_overrides.insert(
        "KERND_TOKEN".to_owned(),
        ["tok_", "must_not_", "leak_99"].concat(),
    );

    let ro_handle = provider.open_session(ro_req).await.unwrap();
    let _ = provider
        .start_turn(&ro_handle, TurnInput::new("review changes"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let ro_argv = read_argv_lines(&log_dir.join("call_1.argv"));
    assert!(ro_argv.windows(2).any(|w| w == ["-p", "--output-format"]));
    assert!(
        ro_argv
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"])
    );
    assert!(
        ro_argv.windows(2).any(|w| w == ["--mode", "ask"]),
        "argv: {ro_argv:?}"
    );
    assert!(
        !ro_argv.iter().any(|a| a == "--sandbox"),
        "read-only should use --mode ask, not --sandbox: {ro_argv:?}"
    );

    let ro_env = std::fs::read_to_string(log_dir.join("call_1.env")).unwrap();
    assert!(ro_env.contains("CURSOR_CONFIG_DIR="), "env: {ro_env}");
    assert!(
        !ro_env.contains("KERND_TOKEN="),
        "KERND_TOKEN leaked into env: {ro_env}"
    );

    let ro_config_dir = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_1.config_dir"))
            .unwrap()
            .trim(),
    );
    assert!(
        !ro_config_dir.exists(),
        "CURSOR_CONFIG_DIR must be deleted after turn ends: {}",
        ro_config_dir.display()
    );

    let ro_cfg: Value = serde_json::from_str(
        &std::fs::read_to_string(log_dir.join("call_1.cli-config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(ro_cfg["mode"], "ask");
    assert_eq!(ro_cfg["mcp"]["enabled"], false);
    assert_eq!(ro_cfg["sandbox"]["network"], false);
    let ro_deny: Vec<&str> = ro_cfg["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(ro_deny.contains(&"Write(**)"));
    assert!(ro_deny.contains(&"WebFetch"));
    assert!(ro_deny.contains(&"Mcp(*)"));
    assert!(ro_deny.contains(&"Write(.git/**)"));
    assert!(ro_deny.contains(&"Read(.env)"));
    assert!(ro_deny.contains(&"Read(*.pem)"));
    assert!(ro_deny.contains(&"Read(*.key)"));

    // 2. Workspace-write role.
    let mut rw_req = SessionRequest::new("developer", &worktree);
    rw_req.permission_mode = PermissionMode::WorkspaceWrite;
    rw_req.writable_roots = vec![worktree.clone()];
    rw_req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    rw_req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let rw_handle = provider.open_session(rw_req).await.unwrap();
    let _ = provider
        .start_turn(&rw_handle, TurnInput::new("implement feature"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let rw_argv = read_argv_lines(&log_dir.join("call_2.argv"));
    assert!(
        rw_argv
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"])
    );
    assert!(
        rw_argv.windows(2).any(|w| w == ["--sandbox", "enabled"]),
        "write role must pass --sandbox enabled: {rw_argv:?}"
    );
    assert!(
        !rw_argv.windows(2).any(|w| w == ["--mode", "ask"]),
        "write role must not pass --mode ask: {rw_argv:?}"
    );

    let rw_config_dir = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_2.config_dir"))
            .unwrap()
            .trim(),
    );
    assert_ne!(
        ro_config_dir, rw_config_dir,
        "each turn must get its own CURSOR_CONFIG_DIR"
    );
    assert!(
        !rw_config_dir.exists(),
        "write turn CURSOR_CONFIG_DIR must be deleted after turn ends"
    );

    let rw_cfg: Value = serde_json::from_str(
        &std::fs::read_to_string(log_dir.join("call_2.cli-config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(rw_cfg["sandbox"]["enabled"], true);
    assert_eq!(rw_cfg["sandbox"]["network"], false);
    assert_eq!(rw_cfg["mcp"]["enabled"], false);
    let writable_roots: Vec<&str> = rw_cfg["sandbox"]["writableRoots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(writable_roots, vec![worktree.to_string_lossy().as_ref()]);

    let rw_deny: Vec<&str> = rw_cfg["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!rw_deny.contains(&"Write(**)"));
    assert!(rw_deny.contains(&"WebFetch"));
    assert!(rw_deny.contains(&"Shell(curl *)"));
    assert!(rw_deny.contains(&"Mcp(*)"));
    assert!(rw_deny.contains(&"Write(.git/**)"));
    assert!(rw_deny.contains(&"Write(**/.git/**)"));
    assert!(rw_deny.contains(&"Read(.env)"));
    assert!(rw_deny.contains(&"Read(.env.*)"));
    assert!(rw_deny.contains(&"Write(.env)"));
    assert!(rw_deny.contains(&"Read(*.pem)"));
    assert!(rw_deny.contains(&"Read(*.key)"));
}
