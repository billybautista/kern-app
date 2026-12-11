//! Normalized agent events and the mandatory crate-boundary redaction sender.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kern_core::{Redactor, StreamRedactor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::contract::TurnStream;
use crate::error::{AgentError, ErrorClass};

/// Role attached to a finalized [`AgentEvent::Message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    Assistant,
    System,
    User,
}

/// Kind of filesystem change reported in [`AgentEvent::FileChanged`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Created,
    Modified,
    Deleted,
    Renamed,
}

/// Kind of interactive request emitted in [`AgentEvent::Request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRequestKind {
    Permission,
    Question,
}

/// Progress of one entry of the agent's plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

/// One entry of [`AgentEvent::PlanUpdated`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub text: String,
    pub status: PlanStatus,
}

/// Normalized events emitted by every [`crate::AgentProvider`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionStarted {
        session_id: String,
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    MessageDelta {
        text: String,
    },
    Message {
        role: MessageRole,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<Value>,
    },
    /// Live fragment of the public reasoning summary of the provider.
    ReasoningDelta {
        text: String,
    },
    /// The complete reasoning summary, once it closes.
    Reasoning {
        text: String,
    },
    /// Live output of a running command.
    CommandOutputDelta {
        call_id: String,
        text: String,
    },
    /// The whole plan of the agent, as of now.
    PlanUpdated {
        entries: Vec<PlanEntry>,
    },
    ToolStarted {
        call_id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    ToolFinished {
        call_id: String,
        name: String,
        #[serde(default)]
        output: Value,
        #[serde(default)]
        is_error: bool,
    },
    FileChanged {
        path: String,
        kind: FileChangeKind,
    },
    Request {
        request_id: String,
        kind: AgentRequestKind,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        details: Option<String>,
        #[serde(default)]
        payload: Value,
    },
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_read_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_write_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
    },
    /// The provider says its quota is about to run out. The turn goes on; the
    /// next one should start on another model.
    UsageWarning {
        /// When the quota resets (RFC 3339), if the provider said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_at: Option<String>,
    },
    TurnCompleted {
        session_id: String,
        final_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<Value>,
    },
    TurnFailed {
        error_class: ErrorClass,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
}

/// Redacts every untrusted string and JSON payload in an [`AgentEvent`].
pub fn redact_agent_event(event: AgentEvent, redactor: &Redactor) -> AgentEvent {
    match event {
        AgentEvent::SessionStarted {
            session_id,
            provider,
            model,
        } => AgentEvent::SessionStarted {
            session_id: redactor.redact(&session_id),
            provider: redactor.redact(&provider),
            model: model.map(|m| redactor.redact(&m)),
        },
        AgentEvent::MessageDelta { text } => AgentEvent::MessageDelta {
            text: redactor.redact(&text),
        },
        AgentEvent::Message {
            role,
            text,
            structured_output,
        } => AgentEvent::Message {
            role,
            text: redactor.redact(&text),
            structured_output: structured_output.map(|v| redactor.redact_json(&v)),
        },
        AgentEvent::ReasoningDelta { text } => AgentEvent::ReasoningDelta {
            text: redactor.redact(&text),
        },
        AgentEvent::Reasoning { text } => AgentEvent::Reasoning {
            text: redactor.redact(&text),
        },
        AgentEvent::CommandOutputDelta { call_id, text } => AgentEvent::CommandOutputDelta {
            call_id: redactor.redact(&call_id),
            text: redactor.redact(&text),
        },
        AgentEvent::PlanUpdated { entries } => AgentEvent::PlanUpdated {
            entries: entries
                .into_iter()
                .map(|entry| PlanEntry {
                    text: redactor.redact(&entry.text),
                    status: entry.status,
                })
                .collect(),
        },
        AgentEvent::ToolStarted {
            call_id,
            name,
            input,
        } => AgentEvent::ToolStarted {
            call_id: redactor.redact(&call_id),
            name: redactor.redact(&name),
            input: redactor.redact_json(&input),
        },
        AgentEvent::ToolFinished {
            call_id,
            name,
            output,
            is_error,
        } => AgentEvent::ToolFinished {
            call_id: redactor.redact(&call_id),
            name: redactor.redact(&name),
            output: redactor.redact_json(&output),
            is_error,
        },
        AgentEvent::FileChanged { path, kind } => AgentEvent::FileChanged {
            path: redactor.redact(&path),
            kind,
        },
        AgentEvent::Request {
            request_id,
            kind,
            title,
            details,
            payload,
        } => AgentEvent::Request {
            request_id: redactor.redact(&request_id),
            kind,
            title: redactor.redact(&title),
            details: details.map(|d| redactor.redact(&d)),
            payload: redactor.redact_json(&payload),
        },
        AgentEvent::Usage { .. } | AgentEvent::UsageWarning { .. } => event,
        AgentEvent::TurnCompleted {
            session_id,
            final_text,
            structured_output,
        } => AgentEvent::TurnCompleted {
            session_id: redactor.redact(&session_id),
            final_text: redactor.redact(&final_text),
            structured_output: structured_output.map(|v| redactor.redact_json(&v)),
        },
        AgentEvent::TurnFailed {
            error_class,
            message,
            reset_at,
            exit_code,
        } => AgentEvent::TurnFailed {
            error_class,
            message: redactor.redact(&message),
            reset_at: reset_at.map(|r| redactor.redact(&r)),
            exit_code,
        },
    }
}

/// Mandatory crate-boundary event sender that enforces redaction on every
/// outgoing [`AgentEvent`], including secrets split across consecutive deltas.
///
/// Reply, reasoning and the output of each command are redacted as separate
/// streams. A stream is only flushed when its own content closes, so an event of
/// another kind in between never releases half a secret.
pub struct RedactedEventSender {
    tx: mpsc::Sender<Result<AgentEvent, AgentError>>,
    redactor: Redactor,
    message: Option<StreamRedactor>,
    reasoning: Option<StreamRedactor>,
    /// Reasoning already streamed that no [`AgentEvent::Reasoning`] closed yet.
    reasoning_text: String,
    commands: BTreeMap<String, StreamRedactor>,
    activity: Arc<AtomicU64>,
}

fn receiver_dropped() -> AgentError {
    AgentError::TransportClosed("turn stream receiver dropped".to_owned())
}

impl RedactedEventSender {
    /// Creates a bounded `(RedactedEventSender, TurnStream)` channel pair.
    pub fn channel(redactor: Redactor, capacity: usize) -> (Self, TurnStream) {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        let activity = Arc::new(AtomicU64::new(0));
        (
            Self {
                tx,
                redactor,
                message: None,
                reasoning: None,
                reasoning_text: String::new(),
                commands: BTreeMap::new(),
                activity: Arc::clone(&activity),
            },
            TurnStream::from_receiver(rx, activity),
        )
    }

    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// Records that the provider is working, even if nothing can be emitted yet.
    pub fn touch(&self) {
        self.activity.fetch_add(1, Ordering::Relaxed);
    }

    async fn forward(&self, event: AgentEvent) -> Result<(), AgentError> {
        self.tx
            .send(Ok(event))
            .await
            .map_err(|_| receiver_dropped())
    }

    /// Redacts and emits `event`. Deltas may be held back until they are safe.
    pub async fn send(&mut self, event: AgentEvent) -> Result<(), AgentError> {
        self.touch();
        match event {
            AgentEvent::MessageDelta { text } => {
                let safe = self
                    .message
                    .get_or_insert_with(|| self.redactor.stream())
                    .push(&text);
                if safe.is_empty() {
                    return Ok(());
                }
                self.forward(AgentEvent::MessageDelta { text: safe }).await
            }
            AgentEvent::ReasoningDelta { text } => {
                let safe = self
                    .reasoning
                    .get_or_insert_with(|| self.redactor.stream())
                    .push(&text);
                if safe.is_empty() {
                    return Ok(());
                }
                self.reasoning_text.push_str(&safe);
                self.forward(AgentEvent::ReasoningDelta { text: safe })
                    .await
            }
            AgentEvent::CommandOutputDelta { call_id, text } => {
                let safe = self
                    .commands
                    .entry(call_id.clone())
                    .or_insert_with(|| self.redactor.stream())
                    .push(&text);
                if safe.is_empty() {
                    return Ok(());
                }
                let call_id = self.redactor.redact(&call_id);
                self.forward(AgentEvent::CommandOutputDelta {
                    call_id,
                    text: safe,
                })
                .await
            }
            AgentEvent::Reasoning { text } => {
                self.flush_reasoning_tail().await?;
                let streamed = std::mem::take(&mut self.reasoning_text);
                let text = if text.is_empty() {
                    streamed
                } else {
                    self.redactor.redact(&text)
                };
                if text.is_empty() {
                    return Ok(());
                }
                self.forward(AgentEvent::Reasoning { text }).await
            }
            other => {
                match &other {
                    AgentEvent::Message { .. } => self.flush_message().await?,
                    AgentEvent::ToolFinished { call_id, .. } => {
                        self.flush_command(call_id).await?;
                    }
                    AgentEvent::TurnCompleted { .. } | AgentEvent::TurnFailed { .. } => {
                        self.flush_deltas().await?;
                    }
                    _ => {}
                }
                // Keeps the order of the turn: what was safe before this event
                // goes out before it.
                self.pause_streams().await?;
                let redacted = redact_agent_event(other, &self.redactor);
                self.forward(redacted).await
            }
        }
    }

    async fn pause_streams(&mut self) -> Result<(), AgentError> {
        if let Some(text) = self.message.as_mut().map(StreamRedactor::pause)
            && !text.is_empty()
        {
            self.forward(AgentEvent::MessageDelta { text }).await?;
        }
        if let Some(text) = self.reasoning.as_mut().map(StreamRedactor::pause)
            && !text.is_empty()
        {
            self.reasoning_text.push_str(&text);
            self.forward(AgentEvent::ReasoningDelta { text }).await?;
        }
        let held: Vec<(String, String)> = self
            .commands
            .iter_mut()
            .map(|(call_id, stream)| (call_id.clone(), stream.pause()))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        for (call_id, text) in held {
            let call_id = self.redactor.redact(&call_id);
            self.forward(AgentEvent::CommandOutputDelta { call_id, text })
                .await?;
        }
        Ok(())
    }

    async fn flush_message(&mut self) -> Result<(), AgentError> {
        match self.message.take().map(StreamRedactor::finish) {
            Some(text) if !text.is_empty() => self.forward(AgentEvent::MessageDelta { text }).await,
            _ => Ok(()),
        }
    }

    async fn flush_reasoning_tail(&mut self) -> Result<(), AgentError> {
        match self.reasoning.take().map(StreamRedactor::finish) {
            Some(text) if !text.is_empty() => {
                self.reasoning_text.push_str(&text);
                self.forward(AgentEvent::ReasoningDelta { text }).await
            }
            _ => Ok(()),
        }
    }

    async fn flush_command(&mut self, call_id: &str) -> Result<(), AgentError> {
        match self.commands.remove(call_id).map(StreamRedactor::finish) {
            Some(text) if !text.is_empty() => {
                let call_id = self.redactor.redact(call_id);
                self.forward(AgentEvent::CommandOutputDelta { call_id, text })
                    .await
            }
            _ => Ok(()),
        }
    }

    /// Flushes every buffered tail and closes the reasoning no provider closed.
    pub async fn flush_deltas(&mut self) -> Result<(), AgentError> {
        self.flush_message().await?;
        self.flush_reasoning_tail().await?;
        let calls: Vec<String> = self.commands.keys().cloned().collect();
        for call_id in calls {
            self.flush_command(&call_id).await?;
        }
        let text = std::mem::take(&mut self.reasoning_text);
        if !text.is_empty() {
            self.forward(AgentEvent::Reasoning { text }).await?;
        }
        Ok(())
    }

    /// Flushes buffered deltas and emits a redacted terminal [`AgentError`].
    pub async fn send_error(&mut self, err: AgentError) {
        let _ = self.flush_deltas().await;
        let redacted = err.redact(&self.redactor);
        let _ = self.tx.send(Err(redacted)).await;
    }

    /// Flushes any remaining buffered deltas before closing the stream.
    pub async fn finish(mut self) {
        let _ = self.flush_deltas().await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use kern_core::{REDACTED, RedactorBuilder};
    use serde_json::json;

    use super::*;

    fn runtime_secret(prefix: &str, middle: &str, suffix: &str) -> String {
        [prefix, middle, suffix].concat()
    }

    #[test]
    fn agent_events_round_trip_serde_for_all_ten_variants() {
        let samples = vec![
            AgentEvent::SessionStarted {
                session_id: "sess-1".to_owned(),
                provider: "cursor".to_owned(),
                model: Some("sonnet-4".to_owned()),
            },
            AgentEvent::MessageDelta {
                text: "hello ".to_owned(),
            },
            AgentEvent::Message {
                role: MessageRole::Assistant,
                text: "hello world".to_owned(),
                structured_output: Some(json!({"ok": true})),
            },
            AgentEvent::ToolStarted {
                call_id: "call-1".to_owned(),
                name: "read_file".to_owned(),
                input: json!({"path": "README.md"}),
            },
            AgentEvent::ToolFinished {
                call_id: "call-1".to_owned(),
                name: "read_file".to_owned(),
                output: json!({"bytes": 42}),
                is_error: false,
            },
            AgentEvent::FileChanged {
                path: "src/lib.rs".to_owned(),
                kind: FileChangeKind::Modified,
            },
            AgentEvent::Request {
                request_id: "req-1".to_owned(),
                kind: AgentRequestKind::Permission,
                title: "Run tests".to_owned(),
                details: Some("cargo test".to_owned()),
                payload: json!({"cmd": "cargo test"}),
            },
            AgentEvent::Usage {
                input_tokens: Some(120),
                output_tokens: Some(45),
                cache_read_tokens: Some(10),
                cache_write_tokens: None,
                cost_usd: Some(0.0025),
            },
            AgentEvent::UsageWarning {
                reset_at: Some("2026-12-11T20:00:00.000Z".to_owned()),
            },
            AgentEvent::TurnCompleted {
                session_id: "sess-1".to_owned(),
                final_text: "done".to_owned(),
                structured_output: Some(json!({"summary": "ok"})),
            },
            AgentEvent::TurnFailed {
                error_class: ErrorClass::RateLimit,
                message: "rate limited".to_owned(),
                reset_at: Some("2026-12-03T01:00:00Z".to_owned()),
                exit_code: Some(1),
            },
        ];

        for event in samples {
            let serialized = serde_json::to_string(&event).unwrap();
            let decoded: AgentEvent = serde_json::from_str(&serialized).unwrap();
            assert_eq!(decoded, event);
        }
    }

    #[tokio::test]
    async fn secrets_split_around_other_events_stay_hidden_in_every_delta_stream() {
        let secret = runtime_secret("env_", "split_secret_", "val_5521");
        let (head, tail) = secret.split_at(secret.len() / 2);
        let mut builder = RedactorBuilder::new();
        builder.add_secret(&secret);
        let (mut sender, stream) = RedactedEventSender::channel(builder.build(), 64);

        let output = |call: &str, text: String| AgentEvent::CommandOutputDelta {
            call_id: call.to_owned(),
            text,
        };
        let events = [
            AgentEvent::MessageDelta {
                text: format!("reply {head}"),
            },
            AgentEvent::ReasoningDelta {
                text: format!("thought {head}"),
            },
            output("a", format!("out {head}")),
            output("b", "unrelated ".to_owned()),
            AgentEvent::ToolStarted {
                call_id: "other".to_owned(),
                name: "read".to_owned(),
                input: json!({}),
            },
            AgentEvent::MessageDelta {
                text: format!("{tail} end"),
            },
            AgentEvent::ReasoningDelta {
                text: format!("{tail} end"),
            },
            output("a", format!("{tail} end")),
            AgentEvent::TurnCompleted {
                session_id: "s".to_owned(),
                final_text: String::new(),
                structured_output: None,
            },
        ];
        for event in events {
            sender.send(event).await.unwrap();
        }
        sender.finish().await;

        let events = stream.collect_all().await.unwrap();
        let (mut reply, mut thought, mut out, mut whole) =
            (String::new(), String::new(), String::new(), Vec::new());
        for event in &events {
            match event {
                AgentEvent::MessageDelta { text } => reply.push_str(text),
                AgentEvent::ReasoningDelta { text } => thought.push_str(text),
                AgentEvent::CommandOutputDelta { call_id, text } if call_id == "a" => {
                    out.push_str(text);
                }
                AgentEvent::Reasoning { text } => whole.push(text.clone()),
                _ => {}
            }
        }
        assert_eq!(reply, format!("reply {REDACTED} end"));
        assert_eq!(thought, format!("thought {REDACTED} end"));
        assert_eq!(out, format!("out {REDACTED} end"));
        // Nobody closed the summary: the sender does, once, before the turn ends.
        assert_eq!(whole, [format!("thought {REDACTED} end")]);
        assert!(matches!(
            events.last(),
            Some(AgentEvent::TurnCompleted { .. })
        ));
        let json = serde_json::to_string(&events).unwrap();
        assert!(!json.contains(head) && !json.contains(tail), "{json}");
    }

    #[tokio::test]
    async fn redaction_strips_secrets_across_all_events_and_split_deltas() {
        let env_secret = runtime_secret("env_", "super_secret_", "val_9981");
        let gh_token = runtime_secret("ghp_", "AbCdEfGhIjKlMnOpQrSt", "UvWxYz1234567890");
        let db_url = runtime_secret("postgres://admin:", "DbPass_4412", "@db.local/kern");

        let mut builder = RedactorBuilder::new();
        builder.add_secret(&env_secret);
        let redactor = builder.build();

        let (mut sender, stream) = RedactedEventSender::channel(redactor, 32);

        // Split the .env secret right across two consecutive message_delta chunks.
        let split_at = env_secret.len() / 2;
        let part_a = format!("token is {}", &env_secret[..split_at]);
        let part_b = format!("{} and url {}", &env_secret[split_at..], db_url);

        sender
            .send(AgentEvent::SessionStarted {
                session_id: "sess-1".to_owned(),
                provider: "fake".to_owned(),
                model: None,
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::MessageDelta { text: part_a })
            .await
            .unwrap();
        sender
            .send(AgentEvent::MessageDelta { text: part_b })
            .await
            .unwrap();
        sender
            .send(AgentEvent::ToolStarted {
                call_id: "c1".to_owned(),
                name: "shell".to_owned(),
                input: json!({"cmd": format!("echo {gh_token}")}),
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::ToolFinished {
                call_id: "c1".to_owned(),
                name: "shell".to_owned(),
                output: json!({"stdout": env_secret}),
                is_error: false,
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::FileChanged {
                path: format!("tmp/{env_secret}.txt"),
                kind: FileChangeKind::Created,
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::Request {
                request_id: "r1".to_owned(),
                kind: AgentRequestKind::Question,
                title: format!("Use {gh_token}?"),
                details: Some(db_url.clone()),
                payload: json!({"secret": env_secret}),
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::Message {
                role: MessageRole::Assistant,
                text: format!("Done with {env_secret}"),
                structured_output: Some(json!({"token": gh_token})),
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::TurnCompleted {
                session_id: "sess-1".to_owned(),
                final_text: format!("Final {db_url}"),
                structured_output: Some(json!({"key": env_secret})),
            })
            .await
            .unwrap();
        sender
            .send(AgentEvent::TurnFailed {
                error_class: ErrorClass::Auth,
                message: format!("Bad token {gh_token}"),
                reset_at: None,
                exit_code: Some(1),
            })
            .await
            .unwrap();
        sender.finish().await;

        let events = stream.collect_all().await.unwrap();
        let all_json = serde_json::to_string(&events).unwrap();

        assert!(
            !all_json.contains(&env_secret),
            "env secret leaked: {all_json}"
        );
        assert!(!all_json.contains(&gh_token), "gh token leaked: {all_json}");
        assert!(
            !all_json.contains("DbPass_4412"),
            "db password leaked: {all_json}"
        );
        assert!(all_json.contains(REDACTED));

        let delta_text: String = events
            .iter()
            .filter_map(|ev| match ev {
                AgentEvent::MessageDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(delta_text.contains("token is [REDACTED]"));
        assert!(!delta_text.contains(&env_secret));
        assert!(!delta_text.contains("DbPass_4412"));
    }
}
