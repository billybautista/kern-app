//! Deterministic fake [`AgentProvider`] that replays `.jsonl` event recordings
//! through [`RedactedEventSender`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;
use ulid::Ulid;

use crate::contract::{
    AgentProvider, AgentRequestResponse, AuthState, BoxFuture, ProviderCapabilities, ProviderModel,
    ProviderStatus, SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use crate::error::AgentError;
use crate::events::{AgentEvent, RedactedEventSender};

/// Source of a single turn's `.jsonl` recording for [`FakeProvider`].
#[derive(Debug, Clone)]
pub enum RecordingSource {
    /// Load JSONL lines from a file on disk when the turn starts.
    File(PathBuf),
    /// Replay JSONL lines directly from an in-memory string.
    Inline(String),
}

struct FakeSessionState {
    request: SessionRequest,
    turn_index: usize,
    active_cancel: Option<watch::Sender<bool>>,
    steered_messages: Vec<String>,
    request_responses: Vec<AgentRequestResponse>,
}

struct FakeProviderInner {
    id: String,
    display_name: String,
    status: Mutex<ProviderStatus>,
    status_calls: AtomicUsize,
    capabilities: ProviderCapabilities,
    models: Vec<ProviderModel>,
    recordings: Vec<RecordingSource>,
    sessions: Mutex<HashMap<SessionId, FakeSessionState>>,
    /// When set, every new session continues the same recording sequence.
    share_turns: AtomicBool,
    shared_turn: AtomicUsize,
}

/// Deterministic provider that replays normalized [`AgentEvent`] JSONL recordings
/// in exact order while enforcing the crate-boundary [`RedactedEventSender`].
#[derive(Clone)]
pub struct FakeProvider {
    inner: Arc<FakeProviderInner>,
}

impl FakeProvider {
    /// Creates a `FakeProvider` that replays a single `.jsonl` file.
    pub fn from_jsonl_path(path: impl Into<PathBuf>) -> Self {
        Self::from_sources(vec![RecordingSource::File(path.into())])
    }

    /// Creates a `FakeProvider` that replays a sequence of `.jsonl` files, one per turn.
    pub fn from_jsonl_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self::from_sources(paths.into_iter().map(RecordingSource::File).collect())
    }

    /// Creates a `FakeProvider` from an in-memory `.jsonl` string.
    pub fn from_jsonl_str(content: impl Into<String>) -> Self {
        Self::from_sources(vec![RecordingSource::Inline(content.into())])
    }

    /// Creates a `FakeProvider` from multiple in-memory `.jsonl` recordings, one per turn.
    pub fn from_jsonl_turns(turns: impl IntoIterator<Item = String>) -> Self {
        Self::from_sources(turns.into_iter().map(RecordingSource::Inline).collect())
    }

    /// Creates a `FakeProvider` from explicit [`RecordingSource`] entries.
    pub fn from_sources(recordings: Vec<RecordingSource>) -> Self {
        Self {
            inner: Arc::new(FakeProviderInner {
                id: "fake".to_owned(),
                display_name: "Fake".to_owned(),
                status: Mutex::new(ProviderStatus {
                    installed: true,
                    version: Some("0.1.0".to_owned()),
                    authenticated: AuthState::Authenticated,
                    binary_path: None,
                    status_note: None,
                }),
                status_calls: AtomicUsize::new(0),
                capabilities: ProviderCapabilities {
                    live_session: true,
                    resume: true,
                    structured_output: true,
                    steer: true,
                    interrupt: true,
                    interactive_permissions: true,
                    token_usage: true,
                    cost: true,
                },
                models: vec![ProviderModel {
                    id: "fake-default".to_owned(),
                    name: "Fake Default".to_owned(),
                    is_default: true,
                    efforts: Vec::new(),
                }],
                recordings,
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Overrides the provider identifier (useful for registry/RPC tests).
    pub fn with_id(self, id: impl Into<String>) -> Self {
        let status = self.current_status();
        Self {
            inner: Arc::new(FakeProviderInner {
                id: id.into(),
                display_name: self.inner.display_name.clone(),
                status: Mutex::new(status),
                status_calls: AtomicUsize::new(0),
                capabilities: self.inner.capabilities,
                models: self.inner.models.clone(),
                recordings: self.inner.recordings.clone(),
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Overrides the human-readable display name.
    pub fn with_display_name(self, display_name: impl Into<String>) -> Self {
        let status = self.current_status();
        Self {
            inner: Arc::new(FakeProviderInner {
                id: self.inner.id.clone(),
                display_name: display_name.into(),
                status: Mutex::new(status),
                status_calls: AtomicUsize::new(0),
                capabilities: self.inner.capabilities,
                models: self.inner.models.clone(),
                recordings: self.inner.recordings.clone(),
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Overrides the static model catalog.
    pub fn with_models(self, models: Vec<ProviderModel>) -> Self {
        let status = self.current_status();
        Self {
            inner: Arc::new(FakeProviderInner {
                id: self.inner.id.clone(),
                display_name: self.inner.display_name.clone(),
                status: Mutex::new(status),
                status_calls: AtomicUsize::new(0),
                capabilities: self.inner.capabilities,
                models,
                recordings: self.inner.recordings.clone(),
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Overrides the reported [`ProviderStatus`].
    pub fn with_status(self, status: ProviderStatus) -> Self {
        Self {
            inner: Arc::new(FakeProviderInner {
                id: self.inner.id.clone(),
                display_name: self.inner.display_name.clone(),
                status: Mutex::new(status),
                status_calls: AtomicUsize::new(0),
                capabilities: self.inner.capabilities,
                models: self.inner.models.clone(),
                recordings: self.inner.recordings.clone(),
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Overrides the reported [`ProviderCapabilities`].
    pub fn with_capabilities(self, capabilities: ProviderCapabilities) -> Self {
        let status = self.current_status();
        Self {
            inner: Arc::new(FakeProviderInner {
                id: self.inner.id.clone(),
                display_name: self.inner.display_name.clone(),
                status: Mutex::new(status),
                status_calls: AtomicUsize::new(0),
                capabilities,
                models: self.inner.models.clone(),
                recordings: self.inner.recordings.clone(),
                sessions: Mutex::new(HashMap::new()),
                share_turns: AtomicBool::new(false),
                shared_turn: AtomicUsize::new(0),
            }),
        }
    }

    /// Replays recordings as one sequence even when each turn opens a new session.
    pub fn share_turns_across_sessions(&self) {
        self.inner.share_turns.store(true, Ordering::SeqCst);
    }

    /// Updates [`ProviderStatus`] in place across all clones of this `FakeProvider`.
    pub fn set_status(&self, status: ProviderStatus) {
        let mut guard = match self.inner.status.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = status;
    }

    /// Returns how many times [`AgentProvider::status`] has been invoked.
    pub fn status_call_count(&self) -> usize {
        self.inner.status_calls.load(Ordering::SeqCst)
    }

    fn current_status(&self) -> ProviderStatus {
        let guard = match self.inner.status.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    }

    /// Returns steered messages recorded for a given session (for test assertions).
    pub fn steered_messages(&self, session_id: &str) -> Vec<String> {
        let guard = match self.inner.sessions.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .get(session_id)
            .map(|s| s.steered_messages.clone())
            .unwrap_or_default()
    }

    /// Returns interactive request responses recorded for a session (for test assertions).
    pub fn request_responses(&self, session_id: &str) -> Vec<AgentRequestResponse> {
        let guard = match self.inner.sessions.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .get(session_id)
            .map(|s| s.request_responses.clone())
            .unwrap_or_default()
    }
}

fn release_turn(inner: &FakeProviderInner, session_id: &str) {
    let mut sessions = match inner.sessions.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(state) = sessions.get_mut(session_id) {
        state.active_cancel = None;
    }
}

impl AgentProvider for FakeProvider {
    fn id(&self) -> &str {
        &self.inner.id
    }

    fn display_name(&self) -> &str {
        &self.inner.display_name
    }

    fn models(&self) -> Vec<ProviderModel> {
        self.inner.models.clone()
    }

    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        self.inner.status_calls.fetch_add(1, Ordering::SeqCst);
        let status = self.current_status();
        Box::pin(async move { Ok(status) })
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities
    }

    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let provider = self.inner.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let id = format!("fake-{}", Ulid::generate());
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            sessions.insert(
                id.clone(),
                FakeSessionState {
                    request,
                    turn_index: 0,
                    active_cancel: None,
                    steered_messages: Vec::new(),
                    request_responses: Vec::new(),
                },
            );
            Ok(SessionHandle { id, provider })
        })
    }

    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let provider = self.inner.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if !inner.capabilities.resume {
                return Err(AgentError::UnsupportedCapability {
                    provider,
                    capability: "resume",
                });
            }
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let next_turn = sessions
                .get(&session_id)
                .map_or(0, |existing| existing.turn_index);
            sessions.insert(
                session_id.clone(),
                FakeSessionState {
                    request,
                    turn_index: next_turn,
                    active_cancel: None,
                    steered_messages: Vec::new(),
                    request_responses: Vec::new(),
                },
            );
            Ok(SessionHandle {
                id: session_id,
                provider,
            })
        })
    }

    fn start_turn(
        &self,
        session: &SessionHandle,
        _input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let (source, redactor, cancel_rx) = {
                let mut sessions = match inner.sessions.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let state = sessions
                    .get_mut(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;

                if state.active_cancel.is_some() {
                    return Err(AgentError::TurnAlreadyActive(session_id.clone()));
                }

                let turn_index = if inner.share_turns.load(Ordering::SeqCst) {
                    inner.shared_turn.fetch_add(1, Ordering::SeqCst)
                } else {
                    let turn_index = state.turn_index;
                    state.turn_index += 1;
                    turn_index
                };
                let source = inner.recordings.get(turn_index).cloned().ok_or_else(|| {
                    AgentError::InvalidRequest(format!(
                        "no fake recording configured for turn {turn_index}"
                    ))
                })?;

                let (cancel_tx, cancel_rx) = watch::channel(false);
                state.active_cancel = Some(cancel_tx);
                (source, state.request.redactor.clone(), cancel_rx)
            };

            let (mut sender, stream) = RedactedEventSender::channel(redactor, 64);
            let inner_cleanup = Arc::clone(&inner);
            let sid_cleanup = session_id.clone();

            tokio::spawn(async move {
                let loaded = match source {
                    RecordingSource::Inline(content) => Ok((None, content)),
                    RecordingSource::File(path) => tokio::fs::read_to_string(&path)
                        .await
                        .map(|content| (Some(path), content))
                        .map_err(AgentError::from),
                };

                match loaded {
                    Err(err) => {
                        sender.send_error(err).await;
                    }
                    Ok((path, content)) => {
                        for (idx, raw_line) in content.lines().enumerate() {
                            if *cancel_rx.borrow() {
                                sender.send_error(AgentError::Cancelled).await;
                                break;
                            }
                            let trimmed = raw_line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<AgentEvent>(trimmed) {
                                Ok(event) => {
                                    // Free the session before the consumer sees the end, so
                                    // it can start the next turn right away.
                                    if matches!(
                                        event,
                                        AgentEvent::TurnCompleted { .. }
                                            | AgentEvent::TurnFailed { .. }
                                    ) {
                                        release_turn(&inner_cleanup, &sid_cleanup);
                                    }
                                    if sender.send(event).await.is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    sender
                                        .send_error(AgentError::InvalidRecording {
                                            path: path.clone(),
                                            line: idx + 1,
                                            message: err.to_string(),
                                        })
                                        .await;
                                    break;
                                }
                            }
                        }
                    }
                }

                release_turn(&inner_cleanup, &sid_cleanup);
                sender.finish().await;
            });

            Ok(stream)
        })
    }

    fn steer_turn(
        &self,
        session: &SessionHandle,
        message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if !inner.capabilities.steer {
                return Err(AgentError::UnsupportedCapability {
                    provider: inner.id.clone(),
                    capability: "steer",
                });
            }
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let state = sessions
                .get_mut(&session_id)
                .ok_or(AgentError::SessionNotFound(session_id))?;
            state.steered_messages.push(message);
            Ok(())
        })
    }

    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if !inner.capabilities.interrupt {
                return Err(AgentError::UnsupportedCapability {
                    provider: inner.id.clone(),
                    capability: "interrupt",
                });
            }
            let sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let state = sessions
                .get(&session_id)
                .ok_or(AgentError::SessionNotFound(session_id))?;
            if let Some(cancel) = &state.active_cancel {
                let _ = cancel.send(true);
            }
            Ok(())
        })
    }

    fn respond_to_request(
        &self,
        session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if !inner.capabilities.interactive_permissions {
                return Err(AgentError::UnsupportedCapability {
                    provider: inner.id.clone(),
                    capability: "interactive_permissions",
                });
            }
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let state = sessions
                .get_mut(&session_id)
                .ok_or(AgentError::SessionNotFound(session_id))?;
            state.request_responses.push(response);
            Ok(())
        })
    }

    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if let Some(state) = sessions.remove(&session.id) {
                if let Some(cancel) = state.active_cancel {
                    let _ = cancel.send(true);
                }
                Ok(())
            } else {
                Err(AgentError::SessionNotFound(session.id))
            }
        })
    }
}
