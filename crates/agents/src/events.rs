//! Normalized agent events and the mandatory crate-boundary redaction sender.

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
        AgentEvent::Usage { .. } => event,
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
/// outgoing [`AgentEvent`], including secrets split across consecutive
/// [`AgentEvent::MessageDelta`] chunks via [`StreamRedactor`].
pub struct RedactedEventSender {
    tx: mpsc::Sender<Result<AgentEvent, AgentError>>,
    redactor: Redactor,
    delta_stream: Option<StreamRedactor>,
}

impl RedactedEventSender {
    /// Creates a bounded `(RedactedEventSender, TurnStream)` channel pair.
    pub fn channel(redactor: Redactor, capacity: usize) -> (Self, TurnStream) {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        (
            Self {
                tx,
                redactor,
                delta_stream: None,
            },
            TurnStream::from_receiver(rx),
        )
    }

    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// Redacts and emits `event`. Consecutive [`AgentEvent::MessageDelta`] events
    /// are streamed through [`StreamRedactor`] and flushed before any non-delta event.
    pub async fn send(&mut self, event: AgentEvent) -> Result<(), AgentError> {
        match event {
            AgentEvent::MessageDelta { text } => {
                let stream = self
                    .delta_stream
                    .get_or_insert_with(|| self.redactor.stream());
                let safe_chunk = stream.push(&text);
                if !safe_chunk.is_empty() {
                    self.tx
                        .send(Ok(AgentEvent::MessageDelta { text: safe_chunk }))
                        .await
                        .map_err(|_| {
                            AgentError::TransportClosed("turn stream receiver dropped".to_owned())
                        })?;
                }
                Ok(())
            }
            other => {
                self.flush_deltas().await?;
                let redacted = redact_agent_event(other, &self.redactor);
                self.tx.send(Ok(redacted)).await.map_err(|_| {
                    AgentError::TransportClosed("turn stream receiver dropped".to_owned())
                })
            }
        }
    }

    /// Flushes any buffered [`AgentEvent::MessageDelta`] tail immediately.
    pub async fn flush_deltas(&mut self) -> Result<(), AgentError> {
        if let Some(stream) = self.delta_stream.take() {
            let tail = stream.finish();
            if !tail.is_empty() {
                self.tx
                    .send(Ok(AgentEvent::MessageDelta { text: tail }))
                    .await
                    .map_err(|_| {
                        AgentError::TransportClosed("turn stream receiver dropped".to_owned())
                    })?;
            }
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
