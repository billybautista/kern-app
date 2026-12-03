#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agents::{
    AgentEvent, AgentProvider, AuthState, CursorProvider, ErrorClass, FileChangeKind,
    ProcessSupervisor, SessionRequest, TurnInput,
};
use kern_core::{EnvPolicy, REDACTED, RedactorBuilder};
use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;
use serde_json::json;

fn fake_cursor_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-cursor-agent.sh")
}

fn review_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "required": ["summary", "approved"],
        "additionalProperties": false,
        "properties": {
            "summary": { "type": "string", "minLength": 1 },
            "approved": { "type": "boolean" }
        }
    })
}

#[tokio::test]
async fn cursor_fixtures_status_new_turn_and_resume_flow() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CursorProvider::with_binary(fake_cursor_binary());
    let status = provider.status().await.unwrap();
    assert!(status.installed);
    assert_eq!(status.version.as_deref(), Some("0.99.0-fixture"));
    assert_eq!(status.authenticated, AuthState::Authenticated);
    assert_eq!(status.status_note, None);

    let mut req = SessionRequest::new("developer", dir.path());
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req.clone()).await.unwrap();

    // Turn 1: fresh turn without --resume.
    let turn1_events = provider
        .start_turn(&handle, TurnInput::new("Inspect and update main.rs"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    assert!(turn1_events.iter().any(|e| matches!(
        e,
        AgentEvent::SessionStarted {
            session_id,
            provider,
            ..
        } if session_id == "cursor-sess-001" && provider == "cursor"
    )));
    assert!(turn1_events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolStarted { call_id, name, .. } if call_id == "tc-1" && name == "readToolCall"
    )));
    assert!(turn1_events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolFinished { call_id, is_error: false, .. } if call_id == "tc-1"
    )));
    assert!(turn1_events.iter().any(|e| matches!(
        e,
        AgentEvent::FileChanged { path, kind } if path == "src/main.rs" && *kind == FileChangeKind::Modified
    )));
    assert!(turn1_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { session_id, .. } if session_id == "cursor-sess-001"
    )));

    let call1_argv = std::fs::read_to_string(log_dir.join("call_1.argv")).unwrap();
    assert!(
        !call1_argv.contains("--resume"),
        "turn 1 should not pass --resume: {call1_argv}"
    );

    // Turn 2 on same handle automatically passes --resume cursor-sess-001.
    let turn2_events = provider
        .start_turn(&handle, TurnInput::new("Continue task"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(turn2_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("resumed session")
    )));
    let call2_argv = std::fs::read_to_string(log_dir.join("call_2.argv")).unwrap();
    assert!(
        call2_argv.contains("--resume\ncursor-sess-001\n"),
        "expected --resume cursor-sess-001 in argv: {call2_argv}"
    );

    // Explicit resume_session also passes --resume <session_id>.
    let resumed_handle = provider
        .resume_session("cursor-sess-explicit".to_owned(), req)
        .await
        .unwrap();
    let _ = provider
        .start_turn(&resumed_handle, TurnInput::new("After restart"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let call3_argv = std::fs::read_to_string(log_dir.join("call_3.argv")).unwrap();
    assert!(
        call3_argv.contains("--resume\ncursor-sess-explicit\n"),
        "expected --resume cursor-sess-explicit in argv: {call3_argv}"
    );

    provider.close(handle).await.unwrap();
    provider.close(resumed_handle).await.unwrap();
}

#[tokio::test]
async fn cursor_fixtures_structured_output_valid_succeeds_in_single_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CursorProvider::with_binary(fake_cursor_binary());
    let mut req = SessionRequest::new("reviewer", dir.path());
    req.output_schema = Some(review_schema());
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req).await.unwrap();
    let events = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_STRUCTURED_VALID"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let completed = events.iter().find_map(|e| match e {
        AgentEvent::TurnCompleted {
            structured_output, ..
        } => structured_output.clone(),
        _ => None,
    });
    assert_eq!(
        completed,
        Some(json!({"summary": "All checks passed", "approved": true}))
    );

    // Schema must have been included in the prompt, and only 1 invocation occurred.
    let call1_argv = std::fs::read_to_string(log_dir.join("call_1.argv")).unwrap();
    assert!(call1_argv.contains("JSON Schema"), "argv: {call1_argv}");
    assert!(
        !log_dir.join("call_2.argv").exists(),
        "unexpected retry call"
    );
}

#[tokio::test]
async fn cursor_fixtures_structured_output_invalid_retries_once_with_resume_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CursorProvider::with_binary(fake_cursor_binary());
    let mut req = SessionRequest::new("reviewer", dir.path());
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req).await.unwrap();
    let mut input = TurnInput::new("SCENARIO_STRUCTURED_FIXABLE");
    input.output_schema = Some(review_schema());

    let events = provider
        .start_turn(&handle, input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let completed = events.iter().find_map(|e| match e {
        AgentEvent::TurnCompleted {
            structured_output, ..
        } => structured_output.clone(),
        _ => None,
    });
    assert_eq!(
        completed,
        Some(json!({"summary": "Repaired output", "approved": true}))
    );

    // Retry must have invoked --resume cursor-sess-fixable, and no 3rd call occurred.
    let call2_argv = std::fs::read_to_string(log_dir.join("call_2.argv")).unwrap();
    assert!(
        call2_argv.contains("--resume\ncursor-sess-fixable\n"),
        "retry must pass --resume: {call2_argv}"
    );
    assert!(
        !log_dir.join("call_3.argv").exists(),
        "must not retry more than once"
    );
}

#[tokio::test]
async fn cursor_fixtures_structured_output_unfixable_fails_after_single_retry_with_agent_error() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CursorProvider::with_binary(fake_cursor_binary());
    let mut req = SessionRequest::new("reviewer", dir.path());
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req).await.unwrap();
    let mut input = TurnInput::new("SCENARIO_STRUCTURED_UNFIXABLE");
    input.output_schema = Some(review_schema());

    let events = provider
        .start_turn(&handle, input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Agent,
                message,
                ..
            } if message.contains("schema validation")
        )),
        "expected TurnFailed(Agent), got: {events:?}"
    );
    assert!(
        log_dir.join("call_2.argv").exists(),
        "expected one retry attempt"
    );
    assert!(
        !log_dir.join("call_3.argv").exists(),
        "must never retry a second time"
    );
}

#[tokio::test]
async fn cursor_fixtures_auth_and_rate_limit_errors_emit_typed_turn_failed() {
    let dir = tempfile::tempdir().unwrap();
    let provider = CursorProvider::with_binary(fake_cursor_binary());

    // Auth error.
    let h1 = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();
    let auth_events = provider
        .start_turn(&h1, TurnInput::new("SCENARIO_AUTH_ERROR"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        auth_events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Auth,
                ..
            }
        )),
        "expected Auth TurnFailed, got: {auth_events:?}"
    );

    // Rate limit error with reset_at.
    let h2 = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();
    let rate_events = provider
        .start_turn(&h2, TurnInput::new("SCENARIO_RATE_LIMIT"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        rate_events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::RateLimit,
                reset_at: Some(ts),
                ..
            } if ts == "2026-12-03T06:30:00Z"
        )),
        "expected RateLimit TurnFailed with reset_at, got: {rate_events:?}"
    );
}

#[tokio::test]
async fn cursor_redaction_strips_split_delta_and_tool_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let part_a = "cur_sec_alpha_";
    let part_b = "beta_987654";
    let full_secret = [part_a, part_b].concat();

    let mut builder = RedactorBuilder::new();
    builder.add_secret(&full_secret);

    let mut req = SessionRequest::new("developer", dir.path());
    req.redactor = builder.build();
    req.env_policy = EnvPolicy::with_allowed(["FAKE_SECRET_PART_A", "FAKE_SECRET_PART_B"]);
    req.env_overrides
        .insert("FAKE_SECRET_PART_A".to_owned(), part_a.to_owned());
    req.env_overrides
        .insert("FAKE_SECRET_PART_B".to_owned(), part_b.to_owned());

    let provider = CursorProvider::with_binary(fake_cursor_binary());
    let handle = provider.open_session(req).await.unwrap();
    let events = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_SECRET_LEAK:run"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let serialized = serde_json::to_string(&events).unwrap();
    assert!(
        !serialized.contains(&full_secret),
        "CursorProvider leaked secret: {serialized}"
    );
    assert!(serialized.contains(REDACTED));
}

fn process_exists(pid: u32) -> bool {
    let raw = i32::try_from(pid).unwrap();
    !matches!(kill(Pid::from_raw(raw), None), Err(Errno::ESRCH))
}

async fn wait_for_file_pid(path: &Path, timeout: Duration) -> u32 {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(content) = std::fs::read_to_string(path)
            && let Ok(pid) = content.trim().parse::<u32>()
        {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for pid file {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_until_dead(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while process_exists(pid) {
        assert!(
            Instant::now() < deadline,
            "process {pid} is still alive after cancellation"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn cursor_fixtures_interrupt_turn_cancels_blocked_process_tree_and_cleans_config_dir() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
    let registry = supervisor.registry();
    let provider = CursorProvider::with_binary(fake_cursor_binary()).with_supervisor(supervisor);

    let mut req = SessionRequest::new("developer", dir.path());
    req.timeout = Duration::from_secs(60);
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req).await.unwrap();
    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_BLOCKING"))
        .await
        .unwrap();

    // Wait until the child has started and emitted its first event while blocking stdout.
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(first, AgentEvent::SessionStarted { .. }));

    let grandchild_pid =
        wait_for_file_pid(&log_dir.join("grandchild.pid"), Duration::from_secs(5)).await;
    assert!(process_exists(grandchild_pid));
    assert_eq!(registry.len(), 1);

    let config_dir = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_1.config_dir"))
            .unwrap()
            .trim(),
    );
    assert!(
        config_dir.exists(),
        "expected CURSOR_CONFIG_DIR to exist while turn is active"
    );

    let started_cancel = Instant::now();
    provider.interrupt_turn(&handle).await.unwrap();

    let remaining = tokio::time::timeout(Duration::from_secs(5), stream.collect_all())
        .await
        .expect("turn did not terminate promptly after interrupt_turn")
        .unwrap();
    assert!(
        started_cancel.elapsed() < Duration::from_secs(5),
        "interrupt_turn took too long: {:?}",
        started_cancel.elapsed()
    );
    assert!(
        remaining.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Fatal,
                message,
                ..
            } if message.contains("interrupted")
        )),
        "expected TurnFailed(Fatal, interrupted), got: {remaining:?}"
    );

    wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
    assert!(registry.is_empty(), "supervisor registry must be empty");
    assert!(
        !config_dir.exists(),
        "CURSOR_CONFIG_DIR must be removed after interruption"
    );

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn cursor_fixtures_close_cancels_blocked_turn_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
    let registry = supervisor.registry();
    let provider = CursorProvider::with_binary(fake_cursor_binary()).with_supervisor(supervisor);

    let mut req = SessionRequest::new("developer", dir.path());
    req.timeout = Duration::from_secs(60);
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CURSOR_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CURSOR_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );

    let handle = provider.open_session(req).await.unwrap();
    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_BLOCKING"))
        .await
        .unwrap();

    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(first, AgentEvent::SessionStarted { .. }));

    let grandchild_pid =
        wait_for_file_pid(&log_dir.join("grandchild.pid"), Duration::from_secs(5)).await;
    assert!(process_exists(grandchild_pid));

    let config_dir = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_1.config_dir"))
            .unwrap()
            .trim(),
    );

    provider.close(handle).await.unwrap();

    let remaining = tokio::time::timeout(Duration::from_secs(5), stream.collect_all())
        .await
        .expect("turn did not terminate promptly after close")
        .unwrap();
    assert!(
        remaining.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Fatal,
                message,
                ..
            } if message.contains("interrupted")
        )),
        "expected TurnFailed(Fatal, interrupted), got: {remaining:?}"
    );

    wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
    assert!(registry.is_empty());
    assert!(!config_dir.exists());
}
