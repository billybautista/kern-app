#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestResponse,
    AntigravityProvider, ErrorClass, FileChangeKind, IdlePolicy, PermissionMode, PlanStatus,
    ProcessSupervisor, SessionHandle, SessionRequest, SupervisedTurn, Supervision, TurnInput,
    TurnStream,
};
use serde_json::json;

fn fake_agy() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-agy.sh")
}

fn request(cwd: &Path, mode: PermissionMode) -> SessionRequest {
    let mut request = SessionRequest::new("developer", cwd);
    request.permission_mode = mode;
    request.timeout = Duration::from_secs(30);
    request
}

async fn open(cwd: &Path) -> (AntigravityProvider, SessionHandle) {
    let provider = AntigravityProvider::with_binary(fake_agy());
    let session = provider
        .open_session(request(cwd, PermissionMode::WorkspaceWrite))
        .await
        .unwrap();
    (provider, session)
}

async fn run(
    provider: &AntigravityProvider,
    session: &SessionHandle,
    prompt: &str,
) -> Vec<AgentEvent> {
    provider
        .start_turn(session, TurnInput::new(prompt))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap()
}

fn reply_of(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn transcript(cwd: &Path) -> String {
    std::fs::read_to_string(cwd.join("transcript.jsonl")).unwrap()
}

async fn next_until_request(stream: &mut TurnStream) -> String {
    while let Some(event) = stream.next().await {
        if let AgentEvent::Request { request_id, .. } = event.unwrap() {
            return request_id;
        }
    }
    panic!("the turn ended without a permission request");
}

#[tokio::test]
async fn a_turn_streams_reasoning_reply_tools_plan_and_files_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (provider, session) = open(dir.path()).await;
    assert_eq!(session.id, "agy-sess-1");

    let events = run(&provider, &session, "SCENARIO_TURN").await;

    let position = |wanted: fn(&AgentEvent) -> bool| events.iter().position(wanted).unwrap();
    let thought = position(|e| matches!(e, AgentEvent::ReasoningDelta { .. }));
    let delta = position(|e| matches!(e, AgentEvent::MessageDelta { .. }));
    let plan = position(|e| matches!(e, AgentEvent::PlanUpdated { .. }));
    let started = position(|e| matches!(e, AgentEvent::ToolStarted { .. }));
    let output = position(|e| matches!(e, AgentEvent::CommandOutputDelta { .. }));
    let finished = position(|e| matches!(e, AgentEvent::ToolFinished { .. }));
    let completed = position(|e| matches!(e, AgentEvent::TurnCompleted { .. }));
    assert!(
        thought < delta && delta < plan && plan < started,
        "{events:?}"
    );
    assert!(started < output && output < finished && finished < completed);
    assert_eq!(completed, events.len() - 1);

    assert_eq!(reply_of(&events), "Reading first. Done.");
    let messages: Vec<&AgentEvent> = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::Message { .. }))
        .collect();
    assert_eq!(messages.len(), 1, "the reply is not repeated: {messages:?}");
    assert!(events.contains(&AgentEvent::Reasoning {
        text: "Looking at the code. ".to_owned()
    }));
    let command_output: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::CommandOutputDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(command_output, "one two ");
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::PlanUpdated { entries } if entries[0].status == PlanStatus::InProgress
    )));
    assert!(events.contains(&AgentEvent::FileChanged {
        path: "notes.md".to_owned(),
        kind: FileChangeKind::Created,
    }));
    provider.close(session).await.unwrap();
}

#[tokio::test]
async fn permissions_are_answered_with_the_option_the_user_chose() {
    let dir = tempfile::tempdir().unwrap();
    let (provider, session) = open(dir.path()).await;

    for (decision, expected) in [
        (AgentRequestDecision::Approve, "allowed"),
        (AgentRequestDecision::Deny, "denied"),
    ] {
        let mut stream = provider
            .start_turn(&session, TurnInput::new("SCENARIO_PERMISSION"))
            .await
            .unwrap();
        let request_id = next_until_request(&mut stream).await;

        // A second turn never reaches the agent while this one waits.
        let second = provider
            .start_turn(&session, TurnInput::new("SECOND_PROMPT"))
            .await;
        assert!(matches!(second, Err(AgentError::TurnAlreadyActive(_))));

        provider
            .respond_to_request(
                &session,
                AgentRequestResponse {
                    request_id,
                    decision,
                    text: None,
                    payload: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(reply_of(&stream.collect_all().await.unwrap()), expected);
    }
    assert!(!transcript(dir.path()).contains("SECOND_PROMPT"));
    assert!(!transcript(dir.path()).contains(r#""optionId":"always""#));
    provider.close(session).await.unwrap();
}

#[tokio::test]
async fn kern_denies_the_network_and_read_only_commands_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let provider = AntigravityProvider::with_binary(fake_agy());
    for (mode, prompt) in [
        (PermissionMode::WorkspaceWrite, "SCENARIO_FETCH"),
        (PermissionMode::ReadOnly, "SCENARIO_PERMISSION"),
    ] {
        let session = provider
            .open_session(request(dir.path(), mode))
            .await
            .unwrap();
        let events = run(&provider, &session, prompt).await;
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::Request { .. }))
        );
        assert_eq!(reply_of(&events), "denied");
        provider.close(session).await.unwrap();
    }
}

#[tokio::test]
async fn cancelling_ends_the_turn_and_closing_leaves_no_process() {
    let dir = tempfile::tempdir().unwrap();
    let supervisor = ProcessSupervisor::new();
    let provider = AntigravityProvider::with_binary(fake_agy()).with_supervisor(supervisor.clone());
    let session = provider
        .open_session(request(dir.path(), PermissionMode::WorkspaceWrite))
        .await
        .unwrap();
    let mut stream = provider
        .start_turn(&session, TurnInput::new("SCENARIO_CANCEL"))
        .await
        .unwrap();
    assert!(stream.next().await.is_some());

    provider.interrupt_turn(&session).await.unwrap();
    let events = stream.collect_all().await.unwrap();
    assert!(matches!(
        events.last(),
        Some(AgentEvent::TurnFailed {
            error_class: ErrorClass::Fatal,
            ..
        })
    ));
    assert!(transcript(dir.path()).contains("session/cancel"));
    // The session survives a clean cancellation.
    assert_eq!(reply_of(&run(&provider, &session, "hi").await), "Hello.");

    provider.close(session).await.unwrap();
    assert!(supervisor.registry().is_empty());
}

#[tokio::test]
async fn a_silent_agent_is_interrupted_and_leaves_no_process() {
    let dir = tempfile::tempdir().unwrap();
    let supervisor = ProcessSupervisor::with_grace_period(Duration::from_millis(100));
    let provider =
        Arc::new(AntigravityProvider::with_binary(fake_agy()).with_supervisor(supervisor.clone()));
    let session = provider
        .open_session(request(dir.path(), PermissionMode::WorkspaceWrite))
        .await
        .unwrap();
    let policy = IdlePolicy {
        warn_after: Duration::from_millis(100),
        timeout: Duration::from_millis(300),
        tick: Duration::from_millis(20),
    };
    let mut turn = SupervisedTurn::start(
        provider,
        &session,
        TurnInput::new("SCENARIO_HANG"),
        Supervision::new("turn", policy),
    )
    .await
    .unwrap();

    let mut last = None;
    while let Some(event) = turn.next().await {
        last = Some(event.unwrap());
    }
    assert!(matches!(
        last,
        Some(AgentEvent::TurnFailed {
            error_class: ErrorClass::Transient,
            ..
        })
    ));
    assert!(supervisor.registry().is_empty(), "a process survived");
}

#[tokio::test]
async fn structured_output_is_validated_and_a_bad_answer_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (provider, session) = open(dir.path()).await;
    let schema = json!({
        "type": "object",
        "required": ["summary"],
        "properties": { "summary": { "type": "string" } }
    });
    let turn = |prompt: &str| {
        let mut input = TurnInput::new(prompt);
        input.output_schema = Some(schema.clone());
        input
    };

    let valid = provider
        .start_turn(&session, turn("SCENARIO_STRUCTURED"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(matches!(
        valid.last(),
        Some(AgentEvent::TurnCompleted { structured_output: Some(value), .. })
            if value["summary"] == "ok"
    ));

    let invalid = provider
        .start_turn(&session, turn("SCENARIO_STRUCTURED_INVALID"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    assert!(matches!(
        invalid.last(),
        Some(AgentEvent::TurnFailed {
            error_class: ErrorClass::Agent,
            ..
        })
    ));
    provider.close(session).await.unwrap();
}

#[tokio::test]
async fn resource_exhausted_is_a_usage_limit_with_its_reset_time() {
    let dir = tempfile::tempdir().unwrap();
    let (provider, session) = open(dir.path()).await;
    let events = run(&provider, &session, "SCENARIO_RATE_LIMIT").await;
    let Some(AgentEvent::TurnFailed {
        error_class,
        reset_at,
        ..
    }) = events.last()
    else {
        panic!("{events:?}");
    };
    assert_eq!(*error_class, ErrorClass::RateLimit);
    assert_eq!(reset_at.as_deref(), Some("2999-01-01T10:00:00Z"));
    provider.close(session).await.unwrap();
}

#[tokio::test]
async fn resuming_loads_the_session_without_replaying_its_history() {
    let dir = tempfile::tempdir().unwrap();
    let provider = AntigravityProvider::with_binary(fake_agy());
    let session = provider
        .resume_session(
            "agy-sess-1".to_owned(),
            request(dir.path(), PermissionMode::ReadOnly),
        )
        .await
        .unwrap();
    assert_eq!(reply_of(&run(&provider, &session, "hi").await), "Hello.");
    assert!(transcript(dir.path()).contains("session/load"));
    provider.close(session).await.unwrap();

    std::fs::write(dir.path().join("no-load"), "").unwrap();
    let refused = provider
        .resume_session(
            "agy-sess-1".to_owned(),
            request(dir.path(), PermissionMode::ReadOnly),
        )
        .await;
    assert!(matches!(
        refused,
        Err(AgentError::UnsupportedCapability { .. })
    ));
}
