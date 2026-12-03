#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use agents::{
    AgentError, AgentEvent, AgentProvider, AgentRequestDecision, AgentRequestResponse, AuthState,
    FakeProvider, FileChangeKind, MessageRole, SessionRequest, TurnInput,
};
use kern_core::{REDACTED, RedactorBuilder};
use serde_json::json;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[tokio::test]
async fn fake_provider_replays_jsonl_recording_in_order_and_supports_full_contract() {
    let dir = tempfile::tempdir().unwrap();
    let provider = FakeProvider::from_jsonl_path(fixture_path("fake_recording_full.jsonl"));

    assert_eq!(provider.id(), "fake");
    let status = provider.status().await.unwrap();
    assert!(status.installed);
    assert_eq!(status.authenticated, AuthState::Authenticated);
    assert!(provider.capabilities().resume);

    let req = SessionRequest::new("developer", dir.path());
    let handle = provider.open_session(req.clone()).await.unwrap();

    let stream = provider
        .start_turn(&handle, TurnInput::new("inspect repo"))
        .await
        .unwrap();
    let events = stream.collect_all().await.unwrap();

    // Consecutive MessageDelta chunks may be re-chunked by StreamRedactor's holdback window,
    // so collapse adjacent deltas before asserting exact order and content.
    let mut normalized: Vec<AgentEvent> = Vec::new();
    for event in events {
        match (normalized.last_mut(), event) {
            (
                Some(AgentEvent::MessageDelta { text: prev }),
                AgentEvent::MessageDelta { text: next },
            ) => prev.push_str(&next),
            (_, ev) => normalized.push(ev),
        }
    }

    assert_eq!(normalized.len(), 8, "events: {normalized:?}");
    assert!(matches!(
        &normalized[0],
        AgentEvent::SessionStarted {
            session_id,
            provider,
            model
        } if session_id == "fake-sess-001" && provider == "fake" && model.as_deref() == Some("fake-model-1")
    ));
    assert_eq!(
        normalized[1],
        AgentEvent::MessageDelta {
            text: "Inspecting the repository...".to_owned()
        }
    );
    assert!(matches!(
        &normalized[2],
        AgentEvent::ToolStarted { call_id, name, .. } if call_id == "call-1" && name == "read_file"
    ));
    assert!(matches!(
        &normalized[3],
        AgentEvent::ToolFinished { call_id, name, is_error: false, .. } if call_id == "call-1" && name == "read_file"
    ));
    assert_eq!(
        normalized[4],
        AgentEvent::FileChanged {
            path: "crates/agents/src/lib.rs".to_owned(),
            kind: FileChangeKind::Modified,
        }
    );
    assert!(matches!(
        &normalized[5],
        AgentEvent::Usage {
            input_tokens: Some(210),
            output_tokens: Some(64),
            ..
        }
    ));
    assert_eq!(
        normalized[6],
        AgentEvent::Message {
            role: MessageRole::Assistant,
            text: "Inspecting the repository... Done.".to_owned(),
            structured_output: None,
        }
    );
    assert_eq!(
        normalized[7],
        AgentEvent::TurnCompleted {
            session_id: "fake-sess-001".to_owned(),
            final_text: "Inspecting the repository... Done.".to_owned(),
            structured_output: None,
        }
    );

    // Exercise steer, respond_to_request, interrupt, resume and close on the trait.
    provider
        .steer_turn(&handle, "keep going".to_owned())
        .await
        .unwrap();
    assert_eq!(provider.steered_messages(&handle.id), vec!["keep going"]);

    provider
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
        .unwrap();
    assert_eq!(provider.request_responses(&handle.id).len(), 1);

    provider.interrupt_turn(&handle).await.unwrap();
    let resumed = provider
        .resume_session(handle.id.clone(), req)
        .await
        .unwrap();
    assert_eq!(resumed.id, handle.id);
    provider.close(resumed).await.unwrap();
}

#[tokio::test]
async fn fake_provider_returns_clear_error_for_malformed_jsonl_without_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let provider = FakeProvider::from_jsonl_path(fixture_path("fake_recording_malformed.jsonl"));
    let handle = provider
        .open_session(SessionRequest::new("developer", dir.path()))
        .await
        .unwrap();

    let stream = provider
        .start_turn(&handle, TurnInput::new("bad recording"))
        .await
        .unwrap();
    let err = stream.collect_all().await.unwrap_err();
    match err {
        AgentError::InvalidRecording { line, .. } => assert_eq!(line, 2),
        other => panic!("expected InvalidRecording on line 2, got {other:?}"),
    }
}

#[tokio::test]
async fn fake_provider_redaction_strips_dotenv_and_split_delta_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let dotenv_secret = ["my_app_", "api_secret_", "xyz7890"].concat();
    let gh_secret = ["ghp_", "1234567890abcdefghij", "KLMNOPQRSTuvwxyz"].concat();

    let split = dotenv_secret.len() / 2;
    let lines = [
        json!({"type": "session_started", "session_id": "s-red", "provider": "fake"}),
        json!({"type": "message_delta", "text": format!("Secret is {}", &dotenv_secret[..split])}),
        json!({"type": "message_delta", "text": format!("{} done", &dotenv_secret[split..])}),
        json!({
            "type": "tool_finished",
            "call_id": "t1",
            "name": "env",
            "output": {"token": gh_secret, "env_val": dotenv_secret},
            "is_error": false
        }),
        json!({
            "type": "turn_completed",
            "session_id": "s-red",
            "final_text": format!("Used {dotenv_secret} and {gh_secret}")
        }),
    ];
    let content = lines
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n");

    let mut builder = RedactorBuilder::new();
    builder.add_dotenv_content(&format!("API_SECRET={dotenv_secret}\n"));

    let mut req = SessionRequest::new("developer", dir.path());
    req.redactor = builder.build();

    let provider = FakeProvider::from_jsonl_str(content);
    let handle = provider.open_session(req).await.unwrap();
    let events = provider
        .start_turn(&handle, TurnInput::new("go"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();

    let serialized = serde_json::to_string(&events).unwrap();
    assert!(
        !serialized.contains(&dotenv_secret),
        "leaked dotenv secret: {serialized}"
    );
    assert!(
        !serialized.contains(&gh_secret),
        "leaked gh token: {serialized}"
    );
    assert!(serialized.contains(REDACTED));

    let combined_deltas: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(combined_deltas, "Secret is [REDACTED] done");
}
