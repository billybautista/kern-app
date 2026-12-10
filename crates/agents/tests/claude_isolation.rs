#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use agents::{
    AgentEvent, AgentProvider, ClaudeProvider, PermissionMode, SessionRequest, TurnInput,
};
use kern_core::EnvPolicy;
use serde_json::Value;

fn fake_claude_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-claude.sh")
}

fn read_argv_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn arg_value<'a>(argv: &'a [String], flag: &str) -> Option<&'a str> {
    argv.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
}

#[tokio::test]
async fn claude_isolation_read_only_and_write_roles_enforce_tools_add_dir_settings_env_and_usage() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    let worktree = dir.path().join("worktree");
    let extra_root = dir.path().join("extra-repo");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::create_dir_all(&extra_root).unwrap();

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
    let caps = provider.capabilities();
    assert!(caps.live_session);
    assert!(caps.resume);
    assert!(caps.structured_output);
    assert!(caps.steer);
    assert!(caps.interrupt);
    assert!(caps.interactive_permissions);
    assert!(caps.token_usage);
    assert!(caps.cost);

    // 1. Read-only role.
    let mut ro_req = SessionRequest::new("reviewer", &worktree);
    ro_req.permission_mode = PermissionMode::ReadOnly;
    ro_req.writable_roots = vec![worktree.clone()]; // must be ignored in ReadOnly
    ro_req.env_policy = EnvPolicy::with_allowed(["FAKE_CLAUDE_LOG_DIR"]);
    ro_req.env_overrides.insert(
        "FAKE_CLAUDE_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    ro_req.env_overrides.insert(
        "KERND_TOKEN".to_owned(),
        ["tok_", "claude_must_not_", "leak_01"].concat(),
    );

    let ro_handle = provider.open_session(ro_req).await.unwrap();
    let ro_events = provider
        .start_turn(&ro_handle, TurnInput::new("Review diff"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    assert!(ro_events.iter().any(|e| matches!(
        e,
        AgentEvent::Usage {
            input_tokens: Some(150),
            output_tokens: Some(45),
            cost_usd: Some(cost),
            ..
        } if (cost - 0.0042).abs() < 1e-6
    )));

    let ro_argv = read_argv_lines(&log_dir.join("call_1.argv"));
    assert!(ro_argv.iter().any(|a| a == "-p"));
    assert_eq!(arg_value(&ro_argv, "--input-format"), Some("stream-json"));
    assert_eq!(arg_value(&ro_argv, "--output-format"), Some("stream-json"));
    assert!(ro_argv.iter().any(|a| a == "--verbose"));
    assert_eq!(arg_value(&ro_argv, "--setting-sources"), Some(""));
    assert!(arg_value(&ro_argv, "--settings").is_some());
    assert!(ro_argv.iter().any(|a| a == "--strict-mcp-config"));
    assert!(
        !ro_argv.iter().any(|a| a == "--add-dir"),
        "ReadOnly must never pass --add-dir: {ro_argv:?}"
    );

    let ro_tools = arg_value(&ro_argv, "--tools").unwrap();
    // `Bash` stays, limited by the allow rules to the git commands that read.
    assert!(ro_tools.split(',').any(|t| t == "Bash"));
    assert_eq!(arg_value(&ro_argv, "--permission-mode"), Some("dontAsk"));
    for forbidden in ["Write", "Edit", "MultiEdit", "NotebookEdit"] {
        assert!(
            !ro_tools.split(',').any(|t| t == forbidden),
            "ReadOnly --tools must exclude {forbidden}: {ro_tools}"
        );
    }
    let ro_disallowed = arg_value(&ro_argv, "--disallowedTools").unwrap();
    for forbidden in ["Write", "Edit", "MultiEdit", "NotebookEdit"] {
        assert!(
            ro_disallowed.split(',').any(|t| t == forbidden),
            "ReadOnly --disallowedTools must include {forbidden}: {ro_disallowed}"
        );
    }

    let ro_env = std::fs::read_to_string(log_dir.join("call_1.env")).unwrap();
    assert!(
        !ro_env.contains("KERND_TOKEN="),
        "KERND_TOKEN leaked into Claude child env: {ro_env}"
    );

    let ro_settings_path = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_1.settings_path"))
            .unwrap()
            .trim(),
    );
    provider.close(ro_handle).await.unwrap();
    assert!(
        !ro_settings_path.exists(),
        "ReadOnly temp settings must be cleaned up on close"
    );

    // 2. Workspace-write role with explicit writable_roots.
    let mut rw_req = SessionRequest::new("developer", &worktree);
    rw_req.permission_mode = PermissionMode::WorkspaceWrite;
    rw_req.writable_roots = vec![worktree.clone(), extra_root.clone()];
    rw_req.env_policy = EnvPolicy::with_allowed(["FAKE_CLAUDE_LOG_DIR"]);
    rw_req.env_overrides.insert(
        "FAKE_CLAUDE_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let rw_handle = provider.open_session(rw_req).await.unwrap();
    let _ = provider
        .start_turn(&rw_handle, TurnInput::new("Implement feature"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let rw_argv = read_argv_lines(&log_dir.join("call_2.argv"));
    assert_eq!(arg_value(&rw_argv, "--setting-sources"), Some(""));
    assert!(rw_argv.iter().any(|a| a == "--strict-mcp-config"));

    let add_dirs: Vec<&str> = rw_argv
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1].as_str())
        .collect();
    assert_eq!(
        add_dirs,
        vec![
            worktree.to_string_lossy().as_ref(),
            extra_root.to_string_lossy().as_ref(),
        ],
        "--add-dir must match writable_roots exactly"
    );

    let rw_settings: Value = serde_json::from_str(
        &std::fs::read_to_string(log_dir.join("call_2.settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(rw_settings["disableAllHooks"], true);
    assert_eq!(rw_settings["enableAllProjectMcpServers"], false);
    let deny: Vec<&str> = rw_settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(deny.contains(&"WebFetch"));
    assert!(deny.contains(&"WebSearch"));
    assert!(deny.contains(&"Bash(curl *)"));
    assert!(deny.contains(&"mcp__*"));
    assert!(deny.contains(&"Write(.git/**)"));
    assert!(deny.contains(&"Write(**/.git/**)"));
    assert!(deny.contains(&"Read(.env)"));
    assert!(deny.contains(&"Read(.env.*)"));
    assert!(deny.contains(&"Read(*.pem)"));
    assert!(deny.contains(&"Read(*.key)"));

    let rw_settings_path = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_2.settings_path"))
            .unwrap()
            .trim(),
    );
    provider.close(rw_handle).await.unwrap();
    assert!(
        !rw_settings_path.exists(),
        "WorkspaceWrite temp settings must be cleaned up on close"
    );
}
