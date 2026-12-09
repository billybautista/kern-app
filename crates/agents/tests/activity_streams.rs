#![allow(clippy::unwrap_used, clippy::expect_used)]
//! What the Claude, Codex and Cursor fixtures stream during one turn.

use std::path::PathBuf;
use std::time::Duration;

use agents::{
    AgentError, AgentEvent, AgentProvider, ClaudeProvider, CodexProvider, CursorProvider,
    SessionRequest, TurnInput,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

async fn activity(provider: &dyn AgentProvider) -> Vec<AgentEvent> {
    let dir = tempfile::tempdir().unwrap();
    let mut request = SessionRequest::new("developer", dir.path());
    request.timeout = Duration::from_secs(30);
    let session = provider.open_session(request).await.unwrap();
    let events = provider
        .start_turn(&session, TurnInput::new("SCENARIO_ACTIVITY"))
        .await
        .unwrap()
        .collect_all()
        .await
        .unwrap();
    provider.close(session).await.unwrap();
    events
}

fn joined(events: &[AgentEvent], pick: fn(&AgentEvent) -> Option<&str>) -> String {
    events.iter().filter_map(pick).collect()
}

fn messages(events: &[AgentEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Message { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn position(events: &[AgentEvent], wanted: fn(&AgentEvent) -> bool) -> usize {
    events
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("missing event in {events:#?}"))
}

/// What every provider owes: partial text, tools and one end, in that order.
fn assert_common(events: &[AgentEvent]) {
    let delta = position(events, |e| matches!(e, AgentEvent::MessageDelta { .. }));
    let started = position(events, |e| matches!(e, AgentEvent::ToolStarted { .. }));
    let finished = position(events, |e| matches!(e, AgentEvent::ToolFinished { .. }));
    assert!(delta < started && started < finished, "{events:#?}");
    let ends = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                AgentEvent::TurnCompleted { .. } | AgentEvent::TurnFailed { .. }
            )
        })
        .count();
    assert_eq!(ends, 1);
    assert!(matches!(
        events.last(),
        Some(AgentEvent::TurnCompleted { .. })
    ));
    assert_eq!(
        joined(events, |e| match e {
            AgentEvent::MessageDelta { text } => Some(text),
            _ => None,
        }),
        "Reading now. All done.",
        "no fragment is repeated"
    );
    assert_eq!(messages(events), ["Reading now. ", "All done."]);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::FileChanged { path, .. } if path == "src/lib.rs"))
    );
}

fn assert_reasoning(events: &[AgentEvent]) {
    let delta = position(events, |e| matches!(e, AgentEvent::ReasoningDelta { .. }));
    let whole = position(events, |e| matches!(e, AgentEvent::Reasoning { .. }));
    let reply = position(events, |e| matches!(e, AgentEvent::MessageDelta { .. }));
    assert!(delta < whole && whole < reply, "{events:#?}");
    assert_eq!(
        joined(events, |e| match e {
            AgentEvent::Reasoning { text } => Some(text),
            _ => None,
        }),
        "Thinking about it. "
    );
}

#[tokio::test]
async fn claude_streams_partial_reasoning_text_and_plan() {
    let events = activity(&ClaudeProvider::with_binary(fixture("fake-claude.sh"))).await;
    assert_common(&events);
    assert_reasoning(&events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::PlanUpdated { .. }))
    );
}

#[tokio::test]
async fn codex_streams_summary_command_output_and_plan_but_never_raw_reasoning() {
    let events = activity(&CodexProvider::with_binary(fixture("fake-codex.sh"))).await;
    assert_common(&events);
    assert_reasoning(&events);
    assert_eq!(
        joined(&events, |e| match e {
            AgentEvent::CommandOutputDelta { text, .. } => Some(text),
            _ => None,
        }),
        "one two "
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::PlanUpdated { .. }))
    );
    assert!(!format!("{events:?}").contains("RAW REASONING"));
}

#[tokio::test]
async fn cursor_streams_partial_text_without_reasoning() {
    let events = activity(&CursorProvider::with_binary(fixture(
        "fake-cursor-agent.sh",
    )))
    .await;
    assert_common(&events);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ReasoningDelta { .. }))
    );
}

#[tokio::test]
async fn a_session_takes_one_turn_at_a_time() {
    let providers: [(Box<dyn AgentProvider>, &str); 3] = [
        (
            Box::new(ClaudeProvider::with_binary(fixture("fake-claude.sh"))),
            "SCENARIO_BLOCKING",
        ),
        (
            Box::new(CodexProvider::with_binary(fixture("fake-codex.sh"))),
            "SCENARIO_BLOCKING",
        ),
        (
            Box::new(CursorProvider::with_binary(fixture("fake-cursor-agent.sh"))),
            "SCENARIO_BLOCKING",
        ),
    ];
    for (provider, prompt) in providers {
        let dir = tempfile::tempdir().unwrap();
        let session = provider
            .open_session(SessionRequest::new("developer", dir.path()))
            .await
            .unwrap();
        // Both race for the reservation: exactly one of them gets it.
        let (first, second) = tokio::join!(
            provider.start_turn(&session, TurnInput::new(prompt)),
            provider.start_turn(&session, TurnInput::new(prompt)),
        );
        let results = [first, second];
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(AgentError::TurnAlreadyActive(_))))
                .count(),
            1,
            "{}",
            provider.id()
        );
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        provider.close(session).await.unwrap();
    }
}
