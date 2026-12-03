#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::process::{Command, Stdio};

use agents::{AgentEvent, ErrorClass};
use kern_core::REDACTED;
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_kernd");

fn fixture_binary(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("agents")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn fake_cursor_binary() -> PathBuf {
    fixture_binary("fake-cursor-agent.sh")
}

fn debug_cmd() -> Command {
    let mut cmd = Command::new(BIN);
    cmd.env_remove("KERND_TOKEN")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn debug_agent_cursor_streams_normalized_events_without_token_or_sqlite() {
    let work_dir = tempfile::tempdir().unwrap();
    let output = debug_cmd()
        .args([
            "debug-agent",
            "cursor",
            "Inspect repository",
            "--cwd",
            work_dir.path().to_str().unwrap(),
            "--binary",
            fake_cursor_binary().to_str().unwrap(),
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}; stdout={stdout}; stderr={stderr}",
        output.status.code()
    );

    let events: Vec<AgentEvent> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<AgentEvent>(l).unwrap())
        .collect();

    assert!(
        events.iter().any(
            |e| matches!(e, AgentEvent::SessionStarted { provider, .. } if provider == "cursor")
        ),
        "expected SessionStarted event: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
        "expected TurnCompleted event: {events:?}"
    );

    // Must not have created any SQLite database in cwd.
    assert!(!work_dir.path().join("kern.db").exists());
}

#[test]
fn debug_agent_cursor_exits_nonzero_when_turn_fails() {
    let work_dir = tempfile::tempdir().unwrap();
    let output = debug_cmd()
        .args([
            "debug-agent",
            "cursor",
            "SCENARIO_AUTH_ERROR",
            "--cwd",
            work_dir.path().to_str().unwrap(),
            "--binary",
            fake_cursor_binary().to_str().unwrap(),
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        !output.status.success(),
        "expected non-zero exit code on turn_failed; stdout={stdout}"
    );

    let events: Vec<AgentEvent> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<AgentEvent>(l).unwrap())
        .collect();

    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Auth,
                ..
            }
        )),
        "expected Auth TurnFailed event: {events:?}"
    );
}

#[test]
fn debug_agent_fake_streams_fixture_and_redacts_cwd_dotenv_secrets() {
    let work_dir = tempfile::tempdir().unwrap();
    let secret = ["dbg_env_", "secret_val_", "55109"].concat();
    std::fs::write(
        work_dir.path().join(".env"),
        format!("APP_SECRET={secret}\n"),
    )
    .unwrap();

    let split = secret.len() / 2;
    let fixture_path = work_dir.path().join("recording.jsonl");
    let lines = [
        json!({"type": "session_started", "session_id": "dbg-1", "provider": "fake"}),
        json!({"type": "message_delta", "text": format!("Value: {}", &secret[..split])}),
        json!({"type": "message_delta", "text": format!("{} ok", &secret[split..])}),
        json!({"type": "turn_completed", "session_id": "dbg-1", "final_text": format!("Value: {secret} ok")}),
    ];
    let fixture_content = lines
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&fixture_path, fixture_content).unwrap();

    let output = debug_cmd()
        .args([
            "debug-agent",
            "fake",
            "hello",
            "--cwd",
            work_dir.path().to_str().unwrap(),
            "--fixture",
            fixture_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}; stdout={stdout}; stderr={stderr}",
        output.status.code()
    );
    assert!(
        !stdout.contains(&secret),
        "secret leaked to stdout: {stdout}"
    );
    assert!(
        !stderr.contains(&secret),
        "secret leaked to stderr: {stderr}"
    );
    assert!(
        stdout.contains(REDACTED),
        "expected [REDACTED] in stdout: {stdout}"
    );

    let events: Vec<AgentEvent> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<AgentEvent>(l).unwrap())
        .collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnCompleted { .. }))
    );
}

#[test]
fn debug_agent_claude_and_codex_stream_normalized_events_without_token_or_sqlite() {
    for (provider_name, script_name) in [("claude", "fake-claude.sh"), ("codex", "fake-codex.sh")] {
        let work_dir = tempfile::tempdir().unwrap();
        let output = debug_cmd()
            .args([
                "debug-agent",
                provider_name,
                "Say hello",
                "--cwd",
                work_dir.path().to_str().unwrap(),
                "--binary",
                fixture_binary(script_name).to_str().unwrap(),
            ])
            .output()
            .unwrap();

        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            output.status.success(),
            "provider={provider_name} expected exit 0, got {:?}; stdout={stdout}; stderr={stderr}",
            output.status.code()
        );

        let events: Vec<AgentEvent> = stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<AgentEvent>(l).unwrap())
            .collect();

        assert!(
            events.iter().any(
                |e| matches!(e, AgentEvent::SessionStarted { provider, .. } if provider == provider_name)
            ),
            "provider={provider_name} expected SessionStarted: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
            "provider={provider_name} expected TurnCompleted: {events:?}"
        );
        assert!(!work_dir.path().join("kern.db").exists());
    }
}

#[test]
fn debug_agent_auto_responds_to_permission_requests_by_permission_mode() {
    let work_dir = tempfile::tempdir().unwrap();

    // Read mode auto-denies.
    let read_out = debug_cmd()
        .args([
            "debug-agent",
            "claude",
            "SCENARIO_PERMISSION",
            "--permission",
            "read",
            "--cwd",
            work_dir.path().to_str().unwrap(),
            "--binary",
            fixture_binary("fake-claude.sh").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(read_out.status.success());
    let read_stdout = String::from_utf8(read_out.stdout).unwrap();
    assert!(read_stdout.contains("Permission denied"), "{read_stdout}");

    // Write mode auto-approves.
    let write_out = debug_cmd()
        .args([
            "debug-agent",
            "codex",
            "SCENARIO_APPROVAL_CMD",
            "--permission",
            "write",
            "--cwd",
            work_dir.path().to_str().unwrap(),
            "--binary",
            fixture_binary("fake-codex.sh").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(write_out.status.success());
    let write_stdout = String::from_utf8(write_out.stdout).unwrap();
    assert!(write_stdout.contains("Command approved"), "{write_stdout}");
}
