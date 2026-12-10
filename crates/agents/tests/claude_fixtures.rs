#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestKind,
    AgentRequestResponse, AuthState, ClaudeProvider, ErrorClass, FileChangeKind, ProcessSupervisor,
    SessionRequest, TurnInput,
};
use kern_core::{EnvPolicy, REDACTED, RedactorBuilder};
use nix::errno::Errno;
use nix::sys::signal::kill;
use nix::unistd::Pid;
use serde_json::json;

fn fake_claude_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-claude.sh")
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
    req.env_policy = EnvPolicy::with_allowed(["FAKE_CLAUDE_LOG_DIR"]);
    req.env_overrides.insert(
        "FAKE_CLAUDE_LOG_DIR".to_owned(),
        log_dir.to_string_lossy().into_owned(),
    );
    req
}

#[tokio::test]
async fn claude_fixtures_status_and_multi_turn_reuses_live_process_with_usage() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::new();
    let registry = supervisor.registry();
    let provider = ClaudeProvider::with_binary(fake_claude_binary()).with_supervisor(supervisor);

    let status = provider.status().await.unwrap();
    assert!(status.installed);
    assert_eq!(status.version.as_deref(), Some("1.2.3"));
    assert_eq!(status.authenticated, AuthState::Authenticated);
    assert_eq!(status.status_note, None);

    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    // Turn 1 spawns the live process.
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
        } if session_id == "claude-sess-001" && provider == "claude"
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::FileChanged {
            path,
            kind: FileChangeKind::Modified
        } if path == "src/lib.rs"
    )));
    assert!(turn1.iter().any(|e| matches!(
        e,
        AgentEvent::Usage {
            input_tokens: Some(150),
            output_tokens: Some(45),
            cache_read_tokens: Some(20),
            cache_write_tokens: Some(10),
            cost_usd: Some(cost),
        } if (cost - 0.0042).abs() < 1e-6
    )));
    let turn1_text = turn1
        .iter()
        .find_map(|e| match e {
            AgentEvent::TurnCompleted { final_text, .. } => Some(final_text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(turn1_text.contains("turn=1"), "turn1: {turn1_text}");

    // Turn 2 reuses the exact same live process without relaunching.
    let turn2 = provider
        .start_turn(&handle, TurnInput::new("Second turn"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let turn2_text = turn2
        .iter()
        .find_map(|e| match e {
            AgentEvent::TurnCompleted { final_text, .. } => Some(final_text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(turn2_text.contains("turn=2"), "turn2: {turn2_text}");
    assert!(
        !log_dir.join("call_2.argv").exists(),
        "second turn must reuse live process without spawning call_2"
    );

    provider.close(handle).await.unwrap();
    assert!(registry.is_empty());
}

#[tokio::test]
async fn claude_fixtures_steer_writes_user_message_to_stdin_mid_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    let mut stream = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_STEER"))
        .await
        .unwrap();

    // Wait for initial output before steering.
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(first, AgentEvent::SessionStarted { .. }));

    provider
        .steer_turn(&handle, "Focus only on tests".to_owned())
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

    let stdin_log = std::fs::read_to_string(log_dir.join("call_1.stdin")).unwrap();
    assert!(
        stdin_log.contains("Focus only on tests"),
        "expected steer text in stdin log: {stdin_log}"
    );
    assert!(
        stdin_log.lines().count() >= 2,
        "expected at least 2 user messages on stdin: {stdin_log}"
    );

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn claude_fixtures_permission_approve_and_deny_via_control_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    // 1. Approve permission.
    let mut stream_allow = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_PERMISSION allow"))
        .await
        .unwrap();

    let req_id = loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), stream_allow.next())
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
    assert_eq!(req_id, "perm-1");

    provider
        .respond_to_request(
            &handle,
            AgentRequestResponse {
                request_id: req_id,
                decision: AgentRequestDecision::Approve,
                text: None,
                payload: None,
            },
        )
        .await
        .unwrap();

    let allow_events = tokio::time::timeout(Duration::from_secs(5), stream_allow.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(allow_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("Permission approved")
    )));

    // 2. Deny permission on the same live session.
    let mut stream_deny = provider
        .start_turn(&handle, TurnInput::new("SCENARIO_PERMISSION deny"))
        .await
        .unwrap();

    let deny_req_id = loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), stream_deny.next())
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
                request_id: deny_req_id,
                decision: AgentRequestDecision::Deny,
                text: Some("Not allowed".to_owned()),
                payload: None,
            },
        )
        .await
        .unwrap();

    let deny_events = tokio::time::timeout(Duration::from_secs(5), stream_deny.collect_all())
        .await
        .unwrap()
        .unwrap();
    assert!(deny_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("Permission denied")
    )));

    let stdin_log = std::fs::read_to_string(log_dir.join("call_1.stdin")).unwrap();
    assert!(stdin_log.contains(r#""behavior":"allow""#), "{stdin_log}");
    assert!(stdin_log.contains(r#""behavior":"deny""#), "{stdin_log}");

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn claude_fixtures_interrupt_stops_turn_and_keeps_session_usable() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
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

    // Session must remain usable on the same live process for a subsequent turn.
    let next_events = provider
        .start_turn(&handle, TurnInput::new("Follow-up after interrupt"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(next_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted { final_text, .. } if final_text.contains("turn=2")
    )));
    assert!(
        !log_dir.join("call_2.argv").exists(),
        "interrupt must not close or relaunch the Claude process"
    );

    provider.close(handle).await.unwrap();
}

#[tokio::test]
async fn claude_fixtures_resume_structured_output_and_rate_limit() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = ClaudeProvider::with_binary(fake_claude_binary());

    // 1. Explicit resume_session passes --resume <session_id>.
    let resumed = provider
        .resume_session(
            "claude-resume-42".to_owned(),
            req_with_log_dir(dir.path(), &log_dir),
        )
        .await
        .unwrap();
    let resume_events = provider
        .start_turn(&resumed, TurnInput::new("Continue"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(resume_events.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted {
            session_id,
            final_text,
            ..
        } if session_id == "claude-resume-42" && final_text.contains("resumed:claude-resume-42")
    )));
    let call1_argv = std::fs::read_to_string(log_dir.join("call_1.argv")).unwrap();
    assert!(
        call1_argv.contains("--resume\nclaude-resume-42\n"),
        "expected --resume in argv: {call1_argv}"
    );

    // 2. Subsequent turn requesting output_schema relaunches with --resume and --json-schema.
    let mut structured_input = TurnInput::new("SCENARIO_STRUCTURED");
    structured_input.output_schema = Some(review_schema());
    let structured_events = provider
        .start_turn(&resumed, structured_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let structured = structured_events.iter().find_map(|e| match e {
        AgentEvent::TurnCompleted {
            structured_output, ..
        } => structured_output.clone(),
        _ => None,
    });
    assert_eq!(
        structured,
        Some(json!({"summary": "Claude review ok", "approved": true}))
    );
    let call2_argv = std::fs::read_to_string(log_dir.join("call_2.argv")).unwrap();
    assert!(
        call2_argv.contains("--resume\nclaude-resume-42\n"),
        "schema change must preserve --resume: {call2_argv}"
    );
    assert!(
        call2_argv.contains("--json-schema\n"),
        "structured turn must pass --json-schema: {call2_argv}"
    );

    // 3. Rate limit emits TurnFailed { error_class: RateLimit, reset_at: Some(..) }.
    let rate_handle = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();
    let rate_events = provider
        .start_turn(&rate_handle, TurnInput::new("SCENARIO_RATE_LIMIT"))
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
            } if ts == "2026-12-03T08:00:00Z"
        )),
        "expected RateLimit with reset_at, got: {rate_events:?}"
    );

    provider.close(resumed).await.unwrap();
    provider.close(rate_handle).await.unwrap();
}

#[tokio::test]
async fn resuming_an_opened_session_gives_the_cli_its_own_conversation_id() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    let provider = ClaudeProvider::with_binary(fake_claude_binary());
    let request = req_with_log_dir(dir.path(), &log_dir);

    let opened = provider.open_session(request.clone()).await.unwrap();
    provider
        .start_turn(&opened, TurnInput::new("First"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let resumed = provider
        .resume_session(opened.id.clone(), request)
        .await
        .unwrap();
    provider
        .start_turn(&resumed, TurnInput::new("Second"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let argv = std::fs::read_to_string(log_dir.join("call_2.argv")).unwrap();
    assert!(argv.contains("--resume\nclaude-sess-001\n"), "{argv}");
    provider.close(resumed).await.unwrap();
}

#[tokio::test]
async fn after_a_restart_only_the_cli_id_resumes_and_an_old_handle_opens_anew() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    let request = req_with_log_dir(dir.path(), &log_dir);
    let before = ClaudeProvider::with_binary(fake_claude_binary());
    let opened = before.open_session(request.clone()).await.unwrap();

    // A new kernd does not know our handle.
    let after = ClaudeProvider::with_binary(fake_claude_binary());
    assert!(matches!(
        after
            .resume_session(opened.id.clone(), request.clone())
            .await,
        Err(AgentError::SessionNotFound(_))
    ));

    // The id the CLI gave the conversation still resumes it.
    let resumed = after
        .resume_session("claude-sess-001".to_owned(), request)
        .await
        .unwrap();
    after
        .start_turn(&resumed, TurnInput::new("Again"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let argv = std::fs::read_to_string(log_dir.join("call_1.argv")).unwrap();
    assert!(argv.contains("--resume\nclaude-sess-001\n"), "{argv}");
    after.close(resumed).await.unwrap();
}

#[tokio::test]
async fn claude_redaction_strips_secrets_across_split_deltas_tools_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let part_a = "cld_sec_partA_";
    let part_b = "partB_994411";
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

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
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
        "ClaudeProvider leaked secret: {serialized}"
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
async fn claude_close_kills_blocked_process_group_and_cleans_settings_tempdir() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(150));
    let registry = supervisor.registry();
    let provider = ClaudeProvider::with_binary(fake_claude_binary()).with_supervisor(supervisor);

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

    let settings_path = PathBuf::from(
        std::fs::read_to_string(log_dir.join("call_1.settings_path"))
            .unwrap()
            .trim(),
    );
    assert!(settings_path.exists());

    provider.close(handle).await.unwrap();

    wait_until_dead(grandchild_pid, Duration::from_secs(3)).await;
    assert!(registry.is_empty(), "supervisor registry must be empty");
    assert!(
        !settings_path.exists(),
        "temporary settings file must be deleted on close"
    );
}

#[tokio::test]
async fn claude_fixtures_structured_output_rejects_invalid_and_accepts_schema_keyword_properties() {
    let dir = tempfile::tempdir().unwrap();
    let provider = ClaudeProvider::with_binary(fake_claude_binary());

    // 1. Invalid structured_output (wrong field type + missing required key) must fail with ErrorClass::Agent.
    let invalid_handle = provider
        .open_session(SessionRequest::new("reviewer", dir.path()))
        .await
        .unwrap();
    let mut invalid_input = TurnInput::new("SCENARIO_STRUCTURED_INVALID");
    invalid_input.output_schema = Some(review_schema());
    let invalid_events = provider
        .start_turn(&invalid_handle, invalid_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(
        invalid_events.iter().any(|e| matches!(
            e,
            AgentEvent::TurnFailed {
                error_class: ErrorClass::Agent,
                message,
                ..
            } if message.contains("schema validation")
        )),
        "expected TurnFailed(Agent) for invalid structured_output, got: {invalid_events:?}"
    );
    assert!(
        !invalid_events
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
        "invalid structured_output must not emit TurnCompleted"
    );
    provider.close(invalid_handle).await.unwrap();

    // 2. Valid structured_output containing JSON Schema keyword `"type"` must be accepted.
    let schema_with_type_key = json!({
        "type": "object",
        "required": ["type", "summary", "approved"],
        "additionalProperties": false,
        "properties": {
            "type": { "type": "string", "enum": ["feature", "bugfix"] },
            "summary": { "type": "string", "minLength": 1 },
            "approved": { "type": "boolean" }
        }
    });
    let valid_handle = provider
        .open_session(SessionRequest::new("reviewer", dir.path()))
        .await
        .unwrap();
    let mut valid_input = TurnInput::new("SCENARIO_STRUCTURED_WITH_TYPE_KEY");
    valid_input.output_schema = Some(schema_with_type_key);
    let valid_events = provider
        .start_turn(&valid_handle, valid_input)
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    let structured = valid_events.iter().find_map(|e| match e {
        AgentEvent::TurnCompleted {
            structured_output, ..
        } => structured_output.clone(),
        _ => None,
    });
    assert_eq!(
        structured,
        Some(json!({
            "type": "feature",
            "summary": "Valid with type keyword",
            "approved": true
        }))
    );
    provider.close(valid_handle).await.unwrap();
}

#[tokio::test]
async fn claude_fixtures_short_timeout_on_fast_turn_does_not_abort_subsequent_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    let provider = ClaudeProvider::with_binary(fake_claude_binary());
    let handle = provider
        .open_session(req_with_log_dir(dir.path(), &log_dir))
        .await
        .unwrap();

    // Turn 1 is the fixture's fast path. 100ms is shorter than shell startup
    // when `cargo test --workspace` schedules this beside the other crates,
    // so the budget covers that delay without being the slow turn's budget.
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

    // Turn 2 sleeps longer than turn 1's budget, with a timeout of its own.
    // Turn 1's timer must NOT wake up and abort/interrupt turn 2.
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

    let stdin_log = std::fs::read_to_string(log_dir.join("call_1.stdin")).unwrap();
    assert!(
        !stdin_log.contains(r#""interrupt""#),
        "turn 1 timer must not send spurious interrupt to stdin: {stdin_log}"
    );

    provider.close(handle).await.unwrap();
}
