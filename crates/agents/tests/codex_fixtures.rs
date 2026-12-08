#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agents::{
    AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestKind, AgentRequestResponse,
    AuthState, CodexProvider, ErrorClass, FileChangeKind, ProcessSupervisor, SessionRequest,
    TurnInput,
};
use kern_core::{EnvPolicy, REDACTED, RedactorBuilder};
use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;
use serde_json::json;

fn fake_codex_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-codex.sh")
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

fn req_with_log_dir(cwd: &Path, log_dir: &Path) -> SessionRequest {
    let mut req = SessionRequest::new("developer", cwd);
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CODEX_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CODEX_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    req
}

#[tokio::test]
async fn codex_fixtures_status_handshake_and_multi_turn_live_session() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::new();
    let registry = supervisor.registry();
    let provider = CodexProvider::with_binary(fake_codex_binary()).with_supervisor(supervisor);

    let status = provider.status().await.unwrap();
    assert!(status.installed);
    assert_eq!(status.version.as_deref(), Some("0.42.1-fixture"));
    assert_eq!(status.authenticated, AuthState::Authenticated);
    assert_eq!(status.status_note, None);

    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();
    assert_eq!(handle.id, "thr-001");

    let turn1 = provider
        .start_turn(&handle, TurnInput::new("First turn"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::SessionStarted {
            session_id,
            provider,
            ..
        } if session_id == "thr-001" && provider == "codex"
    )));
    assert!(
        turn1
            .iter()
            .any(|e| matches!(e, AgentEvent::MessageDelta { .. }))
    );
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::ToolStarted { name, .. } if name == "command_execution"
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::ToolFinished {
            name,
            is_error: false,
            ..
        } if name == "command_execution"
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::FileChanged {
            path,
            kind: FileChangeKind::Modified
        } if path == "src/main.rs"
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::Usage {
            input_tokens: Some(320),
            output_tokens: Some(85),
            cache_read_tokens: Some(40),
            cost_usd: None,
            ..
        }
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted {
            session_id,
            final_text,
            ..
        } if session_id == "thr-001" && final_text.contains("turn 1")
    )));

    // Second turn reuses the live app-server process and thread.
    let turn2 = provider
        .start_turn(&handle, TurnInput::new("Second turn"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(turn2.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("turn 2")
    )));
    assert!(
        !log_dir.join("call_2.argv").exists(),
        "second turn must stay on the same codex app-server process"
    );

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(rpc_log.contains(r#""method":"initialize""#), "{rpc_log}");
    assert!(rpc_log.contains(r#""method":"initialized""#), "{rpc_log}");
    assert!(rpc_log.contains(r#""method":"thread/start""#), "{rpc_log}");

    provider.close(handle).await.unwrap();
    assert!(registry.is_empty());
}

#[tokio::test]
async fn codex_fixtures_steer_sends_turn_steer_mid_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_STEER"))
        .await
        .unwrap();

    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(first, AgentEvent::SessionStarted { .. }));

    provider
        .steer_turn(&handle, "Prioritize unit tests".to_owned())
        .await
        .unwrap();

    let remaining = tokio::time::timeout(Duration::from_secs(5), stream.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(remaining.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("Steer applied.")
    )));

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(rpc_log.contains(r#""method":"turn/steer""#), "{rpc_log}");
    assert!(rpc_log.contains("Prioritize unit tests"), "{rpc_log}");

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn codex_fixtures_command_and_file_approvals_accept_and_decline() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    // 1. Command approval -> Approve (accept).
    let mut cmd_stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_APPROVAL_CMD"))
        .await
        .unwrap();
    let cmd_req_id = loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), cmd_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let AgentEvent::Request {
            request_id,
            kind: AgentRequestKind::Permission,
            ..
        } = ev
        {
            break request_id;
        }
    };
    provider
        .respond_to_request(
            &handle,
            AgentRequestResponse {
                request_id: cmd_req_id,
                decision: AgentRequestDecision::Approve,
                text: None,
                payload: None,
            },
        )
        .await
        .unwrap();
    let cmd_events = tokio::time::timeout(Duration::from_secs(5), cmd_stream.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(cmd_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("Command approved")
    )));

    // 2. File change approval -> Deny (decline).
    let mut file_stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_APPROVAL_FILE"))
        .await
        .unwrap();
    let file_req_id = loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), file_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let AgentEvent::Request {
            request_id,
            kind: AgentRequestKind::Permission,
            ..
        } = ev
        {
            break request_id;
        }
    };
    provider
        .respond_to_request(
            &handle,
            AgentRequestResponse {
                request_id: file_req_id,
                decision: AgentRequestDecision::Deny,
                text: Some("No writes".to_owned()),
                payload: None,
            },
        )
        .await
        .unwrap();
    let file_events = tokio::time::timeout(Duration::from_secs(5), file_stream.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(file_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("File change declined")
    )));

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(rpc_log.contains(r#""decision":"accept""#), "{rpc_log}");
    assert!(rpc_log.contains(r#""decision":"decline""#), "{rpc_log}");

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn codex_fixtures_interrupt_keeps_process_and_thread_usable() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_INTERRUPT"))
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(first, AgentEvent::SessionStarted { .. }));

    provider.interrupt_turn(&handle).await.unwrap();

    let events = tokio::time::timeout(Duration::from_secs(5), stream.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnFailed {
            error_class: ErrorClass::Fatal,
            message,
            ..
        } if message.contains("interrupted")
    )));

    // Subsequent turn works on the same process and thread without restarting.
    let next = provider
        .start_turn(&handle, TurnInput::new("After interrupt"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(next.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("turn 2")
    )));
    assert!(!log_dir.join("call_2.argv").exists());

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(
        rpc_log.contains(r#""method":"turn/interrupt""#),
        "{rpc_log}"
    );

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn codex_fixtures_resume_structured_output_and_crash_handling() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CodexProvider::with_binary(fake_codex_binary());

    // 1. Resume thread with explicit ID via thread/resume.
    let resumed = provider
        .resume_session(
            "thr-resumed-77".to_owned(),
            req_with_log_dir(dir.path(), &log_dir),
        )
        .await
        .unwrap();
    assert_eq!(resumed.id, "thr-resumed-77");

    // 2. Structured output passes outputSchema in turn/start and validates JSON.
    let mut structured_input = TurnInput::new("SCENARIO_STRUCTURED");
    structured_input.output_schema = Some(review_schema());
    let events = provider
        .start_turn(&resumed, structured_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let structured = events.iter().find_map(|e| match e {
        AgentEvent::TurnCompleted {
            session_id,
            structured_output,
            ..
        } => Some((session_id.clone(), structured_output.clone())),
        _ => None,
    });
    assert_eq!(
        structured,
        Some((
            "thr-resumed-77".to_owned(),
            Some(json!({"summary": "Codex review ok", "approved": true}))
        ))
    );

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(rpc_log.contains(r#""method":"thread/resume""#), "{rpc_log}");
    assert!(
        rpc_log.contains(r#""threadId":"thr-resumed-77""#),
        "{rpc_log}"
    );
    assert!(rpc_log.contains(r#""outputSchema""#), "{rpc_log}");

    provider.close(resumed).await.unwrap();

    // 3. Sudden process crash emits TurnFailed cleanly without hanging.
    let crash_handle = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();
    let crash_events = provider
        .start_turn(&crash_handle, TurnInput::new("SCENARIO_CRASH"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        crash_events
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnFailed { .. })),
        "expected TurnFailed on process crash, got: {crash_events:?}"
    );
    provider.close(crash_handle).await.unwrap();
}

#[tokio::test]
async fn codex_fixtures_usage_limit_is_a_rate_limit_with_its_reset_time() {
    let dir = tempfile::tempdir().unwrap();
    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();
    let events = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_RATE_LIMIT"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::RateLimit,
                reset_at: Some(at),
                ..
            } if at == "2026-12-03T09:00:00Z"
        )),
        "expected RateLimit with its reset time, got: {events:?}"
    );
    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn codex_redaction_strips_secrets_across_split_deltas_tools_and_approvals() {
    let dir = tempfile::tempdir().unwrap();
    let part_a = "cdx_sec_alpha_";
    let part_b = "omega_882200";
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

    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider.open_session(req).await.unwrap();
    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_SECRET_LEAK"))
        .await
        .unwrap();

    let mut events = Vec::new();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
    {
        let ev = item.unwrap();
        if let AgentEvent::Request { request_id, .. } = &ev {
            provider
                .respond_to_request(
                    &handle,
                    AgentRequestResponse {
                        request_id: request_id.clone(),
                        decision: AgentRequestDecision::Approve,
                        text: None,
                        payload: None,
                    },
                )
                .await
                .unwrap();
        }
        events.push(ev);
    }

    let serialized = serde_json::to_string(&events).unwrap();
    assert!(
        !serialized.contains(&full_secret),
        "CodexProvider leaked secret: {serialized}"
    );
    assert!(serialized.contains(REDACTED));

    provider.close(handle).await.unwrap();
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
            "process {pid} still alive after close"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn codex_close_kills_blocked_process_group_and_clears_registry() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
    let registry = supervisor.registry();
    let provider = CodexProvider::with_binary(fake_codex_binary()).with_supervisor(supervisor);

    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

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
    assert_eq!(registry.len(), 1);

    provider.close(handle).await.unwrap();

    wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
    assert!(registry.is_empty(), "supervisor registry must be empty");
}

#[tokio::test]
async fn codex_fixtures_short_timeout_on_fast_turn_does_not_interrupt_subsequent_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = CodexProvider::with_binary(fake_codex_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    // Turn 1 is the fixture's fast path. 100ms is shorter than shell startup
    // when `cargo test --workspace` schedules this beside the other crates.
    let mut turn1_input = TurnInput::new("Fast first turn");
    turn1_input.timeout = Some(Duration::from_secs(2));
    let turn1_events = provider
        .start_turn(&handle, turn1_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        turn1_events
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
        "turn 1 should complete normally: {turn1_events:?}"
    );

    // Turn 2 sleeps longer than turn 1's budget. Turn 1's timer must NOT fire
    // and send a spurious turn/interrupt during turn 2.
    let mut turn2_input = TurnInput::new("SCENARIO_SLOW");
    turn2_input.timeout = Some(Duration::from_secs(15));
    let turn2_events = provider
        .start_turn(&handle, turn2_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        turn2_events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("slow turn 2 completed")
        )),
        "turn 2 must complete without spurious timeout from turn 1: {turn2_events:?}"
    );

    let rpc_log = std::fs::read_to_string(log_dir.join("call_1.rpc")).unwrap();
    assert!(
        !rpc_log.contains(r#""method":"turn/interrupt""#),
        "turn 1 timer must not send spurious turn/interrupt: {rpc_log}"
    );

    provider.close(handle).await.unwrap();
}
