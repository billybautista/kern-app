//! Unified agent provider contract and request/capability types.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::Stream;
pub use futures::future::BoxFuture;
use kern_core::{EnvPolicy, Redactor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::error::AgentError;
use crate::events::AgentEvent;

/// Opaque session identifier assigned by a provider.
pub type SessionId = String;

/// Hard cap of a single agent turn. Silence is bounded by the idle timeout of
/// [`crate::SupervisedTurn`]; a turn that keeps working may take much longer.
pub const DEFAULT_TURN_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);

/// Authentication state reported by [`AgentProvider::status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    Authenticated,
    Unauthenticated,
    Unknown,
}

/// Closed diagnostic note for [`ProviderStatus`]; never contains free-form CLI output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatusNote {
    BinaryNotFound,
    VersionCheckFailed,
    AuthCheckFailed,
    AuthCheckTimedOut,
}

/// Model descriptor advertised by an [`AgentProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    /// Effort levels the model takes, from less to more. Empty when unknown.
    #[serde(default)]
    pub efforts: Vec<String>,
}

/// Passive status check for an agent provider (must never open a live session).
///
/// Raw CLI output from version or login checks is classified in memory and
/// discarded so account details (email, name, organization, plan, account id)
/// are never stored, logged or forwarded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub installed: bool,
    /// Normalized version token (e.g. `1.2.3`), never arbitrary CLI text.
    pub version: Option<String>,
    pub authenticated: AuthState,
    /// Internal-only resolved binary path; never exposed on the wire protocol.
    pub binary_path: Option<PathBuf>,
    /// Closed diagnostic note when detection or auth check did not complete cleanly.
    pub status_note: Option<ProviderStatusNote>,
}

/// Honest capabilities advertised by an [`AgentProvider`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub live_session: bool,
    pub resume: bool,
    pub structured_output: bool,
    pub steer: bool,
    pub interrupt: bool,
    pub interactive_permissions: bool,
    pub token_usage: bool,
    pub cost: bool,
}

/// Filesystem/action permission mode granted to an agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    ReadOnly,
    WorkspaceWrite,
}

/// Know-how the agent loads only when its description fits the request. Each
/// provider gets it its own way: Claude Code as a skill of a plugin, the rest
/// inside the instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSkill {
    /// Lowercase words joined by `-`.
    pub name: String,
    /// When to use it, in one or two sentences.
    pub description: String,
    pub body: String,
}

/// Configuration for opening or resuming an agent session.
#[derive(Debug, Clone)]
pub struct SessionRequest {
    pub role: String,
    pub working_dir: PathBuf,
    pub writable_roots: Vec<PathBuf>,
    /// Other directories the session may read without asking.
    pub readable_roots: Vec<PathBuf>,
    pub sandbox_profile: Option<String>,
    pub permission_mode: PermissionMode,
    pub env_policy: EnvPolicy,
    pub env_overrides: BTreeMap<String, String>,
    pub instructions: String,
    pub output_schema: Option<Value>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub timeout: Duration,
    pub redactor: Redactor,
    pub skills: Vec<AgentSkill>,
}

impl SessionRequest {
    /// The instructions with the skills written in, for providers that cannot
    /// load a skill on their own.
    pub fn instructions_with_skills(&self) -> String {
        let mut text = self.instructions.trim().to_owned();
        if self.skills.is_empty() {
            return text;
        }
        text.push_str(
            "\n\n# Skills\n\nFollow a skill only when its \"Use when\" fits the request; otherwise ignore it.",
        );
        for skill in &self.skills {
            text.push_str(&format!(
                "\n\n## Skill: {}\n\nUse when: {}\n\n{}",
                skill.name,
                skill.description.trim(),
                skill.body.trim()
            ));
        }
        text
    }

    /// Creates a read-only session request with minimal environment policy and default timeout.
    pub fn new(role: impl Into<String>, working_dir: impl Into<PathBuf>) -> Self {
        Self {
            role: role.into(),
            working_dir: working_dir.into(),
            writable_roots: Vec::new(),
            readable_roots: Vec::new(),
            sandbox_profile: None,
            permission_mode: PermissionMode::ReadOnly,
            env_policy: EnvPolicy::minimal(),
            env_overrides: BTreeMap::new(),
            instructions: String::new(),
            output_schema: None,
            model: None,
            effort: None,
            timeout: DEFAULT_TURN_TIMEOUT,
            redactor: Redactor::new(),
            skills: Vec::new(),
        }
    }
}

/// Input for starting a single turn within an open session.
#[derive(Debug, Clone)]
pub struct TurnInput {
    pub prompt: String,
    pub output_schema: Option<Value>,
    pub timeout: Option<Duration>,
}

impl TurnInput {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            output_schema: None,
            timeout: None,
        }
    }
}

/// Handle identifying an active or resumable session owned by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHandle {
    pub id: SessionId,
    pub provider: String,
}

/// Decision sent back in response to an [`AgentEvent::Request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRequestDecision {
    Approve,
    Deny,
    Answer,
}

/// Response to an interactive permission or question request from an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRequestResponse {
    pub request_id: String,
    pub decision: AgentRequestDecision,
    pub text: Option<String>,
    pub payload: Option<Value>,
}

/// Stream of normalized, already-redacted [`AgentEvent`]s for a single turn.
///
/// Can only be constructed through [`crate::events::RedactedEventSender`],
/// guaranteeing that no event exits `crates/agents` unredacted.
pub struct TurnStream {
    rx: mpsc::Receiver<Result<AgentEvent, AgentError>>,
    activity: Arc<AtomicU64>,
}

impl TurnStream {
    pub(crate) fn from_receiver(
        rx: mpsc::Receiver<Result<AgentEvent, AgentError>>,
        activity: Arc<AtomicU64>,
    ) -> Self {
        Self { rx, activity }
    }

    /// Grows each time the provider shows it is working, including output that is
    /// still held back by the redactor.
    pub(crate) fn activity(&self) -> u64 {
        self.activity.load(Ordering::Relaxed)
    }

    /// Receives the next redacted event (or terminal stream error).
    pub async fn next(&mut self) -> Option<Result<AgentEvent, AgentError>> {
        self.rx.recv().await
    }

    /// Drains all remaining events into a vector, failing on the first stream error.
    pub async fn collect_all(mut self) -> Result<Vec<AgentEvent>, AgentError> {
        let mut events = Vec::new();
        while let Some(item) = self.rx.recv().await {
            events.push(item?);
        }
        Ok(events)
    }
}

impl Stream for TurnStream {
    type Item = Result<AgentEvent, AgentError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// Unified dyn-compatible contract implemented by every agent provider.
pub trait AgentProvider: Send + Sync {
    /// Stable provider identifier (e.g. `"claude"`, `"codex"`, `"cursor"`, `"fake"`).
    fn id(&self) -> &str;

    /// Human-readable display name for this provider.
    fn display_name(&self) -> &str {
        self.id()
    }

    /// Models offered by this provider, as last reported by
    /// [`AgentProvider::refresh_models`] (must never spawn processes).
    fn models(&self) -> Vec<ProviderModel> {
        Vec::new()
    }

    /// Asks the CLI for its models, at most once in a while. Never starts a turn;
    /// a failure keeps the models already known.
    fn refresh_models(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Passive installation/auth check; must never start a live agent session.
    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>>;

    /// Honest capabilities supported by this provider.
    fn capabilities(&self) -> ProviderCapabilities;

    /// Opens a fresh session for the requested role and policy.
    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>>;

    /// Resumes an existing session by provider-assigned [`SessionId`].
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>>;

    /// Starts a new turn in `session` and returns a stream of redacted events.
    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>>;

    /// Injects steering input into an in-flight turn (if supported).
    fn steer_turn(
        &self,
        session: &SessionHandle,
        message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>>;

    /// Interrupts an in-flight turn without closing the session (if supported).
    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>>;

    /// Responds to an interactive permission or question request (if supported).
    fn respond_to_request(
        &self,
        session: &SessionHandle,
        response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>>;

    /// Closes a session and releases any associated resources.
    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>>;
}
