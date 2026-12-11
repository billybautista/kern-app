//! Antigravity (`agy acp`) [`AgentProvider`] adapter: the Agent Client Protocol
//! over [`StdioJsonRpc`].
//!
//! One supervised process per session. Kern advertises no filesystem or terminal
//! capability, so every tool runs inside the sandboxed agent process and asks
//! through `session/request_permission`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::time::{Instant, sleep_until};

use crate::contract::{
    AgentProvider, AgentRequestDecision, AgentRequestResponse, AuthState, BoxFuture,
    PermissionMode, ProviderCapabilities, ProviderModel, ProviderStatus, ProviderStatusNote,
    SessionHandle, SessionId, SessionRequest, TurnInput, TurnStream,
};
use crate::error::{AgentError, ErrorClass};
use crate::events::{
    AgentEvent, AgentRequestKind, FileChangeKind, MessageRole, PlanEntry, PlanStatus,
    RedactedEventSender,
};
use crate::model_discovery::{ModelCatalog, discover_antigravity_models};
use crate::provider_status_check::{
    DEFAULT_STATUS_CHECK_TIMEOUT, classify_provider_error, normalize_version, resolve_binary_path,
};
use crate::schema::extract_and_validate;
use crate::supervisor::{ProcessSupervisor, SpawnSpec, StdioConfig, SupervisedChild};
use crate::transport::{
    DEFAULT_MAX_LINE_BYTES, IncomingNotification, IncomingRequest, JsonRpcChannels, StdioJsonRpc,
};

/// Default executable name of the Antigravity CLI.
pub const DEFAULT_ANTIGRAVITY_BINARY: &str = "agy";

const PROVIDER: &str = "antigravity";
const ACP_PROTOCOL_VERSION: u32 = 1;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the agent has to answer `session/cancel` before its process is ended.
const CANCEL_GRACE: Duration = Duration::from_secs(3);
const MAX_STDERR_BYTES: usize = 64 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct PendingPermission {
    incoming: IncomingRequest,
    options: Vec<Value>,
}

struct AcpSession {
    request: SessionRequest,
    id: String,
    rpc: StdioJsonRpc,
    /// Held by the running turn, which is the only reader.
    channels: AsyncMutex<JsonRpcChannels>,
    child: AsyncMutex<SupervisedChild>,
    /// Cancellation of the running turn; `Some` reserves the session.
    active: Mutex<Option<watch::Sender<bool>>>,
    pending: AsyncMutex<HashMap<String, PendingPermission>>,
    next_request: AtomicU64,
    alive: AtomicBool,
    instructed: AtomicBool,
    stderr: Arc<Mutex<String>>,
}

impl AcpSession {
    async fn kill(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.child.lock().await.cancel().await;
    }

    async fn cancel_pending_permissions(&self) {
        let pending: Vec<PendingPermission> = self
            .pending
            .lock()
            .await
            .drain()
            .map(|(_, request)| request)
            .collect();
        for request in pending {
            let _ = request.incoming.respond_ok(cancelled_outcome()).await;
        }
    }
}

struct Inner {
    binary: PathBuf,
    supervisor: ProcessSupervisor,
    max_line_bytes: usize,
    sessions: AsyncMutex<HashMap<SessionId, Arc<AcpSession>>>,
    catalog: ModelCatalog,
}

/// [`AgentProvider`] implementation backed by `agy acp`.
#[derive(Clone)]
pub struct AntigravityProvider {
    inner: Arc<Inner>,
}

impl Default for AntigravityProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AntigravityProvider {
    pub fn new() -> Self {
        Self::with_binary(DEFAULT_ANTIGRAVITY_BINARY)
    }

    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                binary: binary.into(),
                supervisor: ProcessSupervisor::new(),
                max_line_bytes: DEFAULT_MAX_LINE_BYTES,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    pub fn with_supervisor(self, supervisor: ProcessSupervisor) -> Self {
        Self {
            inner: Arc::new(Inner {
                binary: self.inner.binary.clone(),
                supervisor,
                max_line_bytes: self.inner.max_line_bytes,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    async fn session(&self, id: &str) -> Result<Arc<AcpSession>, AgentError> {
        self.inner
            .sessions
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| AgentError::SessionNotFound(id.to_owned()))
    }
}

impl AgentProvider for AntigravityProvider {
    fn id(&self) -> &str {
        PROVIDER
    }

    fn display_name(&self) -> &str {
        "Antigravity"
    }

    /// `agy` has no passive login check, so authentication stays unknown.
    fn models(&self) -> Vec<ProviderModel> {
        self.inner.catalog.models_or(Vec::new)
    }

    fn refresh_models(&self) -> BoxFuture<'_, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if inner.catalog.claim_refresh()
                && let Ok(models) =
                    discover_antigravity_models(&inner.binary, &inner.supervisor).await
            {
                inner.catalog.store(models);
            }
        })
    }

    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        Box::pin(
            async move { Ok(passive_status(&self.inner.binary, &self.inner.supervisor).await) },
        )
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            live_session: true,
            resume: true,
            structured_output: true,
            steer: false,
            interrupt: true,
            interactive_permissions: true,
            token_usage: false,
            cost: false,
        }
    }

    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        Box::pin(async move { launch(&self.inner, request, None).await })
    }

    /// Fails when the agent does not announce `loadSession`.
    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        Box::pin(async move { launch(&self.inner, request, Some(session_id)).await })
    }

    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let id = session.id.clone();
        Box::pin(async move {
            let session = self.session(&id).await?;
            if !session.alive.load(Ordering::SeqCst) {
                return Err(AgentError::TransportClosed(
                    "agy acp process is no longer running".to_owned(),
                ));
            }
            let cancel = {
                let mut active = lock(&session.active);
                if active.is_some() {
                    return Err(AgentError::TurnAlreadyActive(id));
                }
                let (cancel_tx, cancel_rx) = watch::channel(false);
                *active = Some(cancel_tx);
                cancel_rx
            };
            let (sender, stream) =
                RedactedEventSender::channel(session.request.redactor.clone(), 64);
            tokio::spawn(run_turn(session, input, sender, cancel));
            Ok(stream)
        })
    }

    fn steer_turn(
        &self,
        _session: &SessionHandle,
        _message: String,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async {
            Err(AgentError::UnsupportedCapability {
                provider: PROVIDER.to_owned(),
                capability: "steer",
            })
        })
    }

    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let id = session.id.clone();
        Box::pin(async move {
            let session = self.session(&id).await?;
            if let Some(cancel) = lock(&session.active).as_ref() {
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
        let id = session.id.clone();
        Box::pin(async move {
            let session = self.session(&id).await?;
            let pending = session
                .pending
                .lock()
                .await
                .remove(&response.request_id)
                .ok_or_else(|| {
                    AgentError::InvalidRequest(format!(
                        "no pending antigravity permission '{}'",
                        response.request_id
                    ))
                })?;
            // Only once: an "always" grant would skip Kern the next time.
            let kinds: &[&str] = match response.decision {
                AgentRequestDecision::Approve | AgentRequestDecision::Answer => &["allow_once"],
                AgentRequestDecision::Deny => &["reject_once", "reject_always"],
            };
            let outcome = selected_outcome(&pending.options, kinds);
            pending.incoming.respond_ok(outcome).await
        })
    }

    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async move {
            let removed = self.inner.sessions.lock().await.remove(&session.id);
            let Some(removed) = removed else {
                return Err(AgentError::SessionNotFound(session.id));
            };
            if let Some(cancel) = lock(&removed.active).as_ref() {
                let _ = cancel.send(true);
            }
            removed.kill().await;
            Ok(())
        })
    }
}

async fn passive_status(binary: &Path, supervisor: &ProcessSupervisor) -> ProviderStatus {
    let Some(resolved) = resolve_binary_path(binary) else {
        return ProviderStatus {
            installed: false,
            version: None,
            authenticated: AuthState::Unknown,
            binary_path: None,
            status_note: Some(ProviderStatusNote::BinaryNotFound),
        };
    };
    let cwd = std::env::temp_dir();
    let mut spec = SpawnSpec::new(resolved.to_string_lossy().into_owned(), &cwd);
    spec.args = vec!["--version".to_owned()];
    let version = match supervisor
        .run_to_output(spec, DEFAULT_STATUS_CHECK_TIMEOUT)
        .await
    {
        Ok(out) if out.status.success() => normalize_version(&String::from_utf8_lossy(&out.stdout)),
        _ => None,
    };
    ProviderStatus {
        installed: true,
        status_note: version
            .is_none()
            .then_some(ProviderStatusNote::VersionCheckFailed),
        version,
        authenticated: AuthState::Unknown,
        binary_path: Some(resolved),
    }
}

async fn launch(
    inner: &Inner,
    request: SessionRequest,
    resume: Option<String>,
) -> Result<SessionHandle, AgentError> {
    let mut spec = SpawnSpec::new(
        inner.binary.to_string_lossy().into_owned(),
        &request.working_dir,
    );
    spec.sandbox_profile = request
        .sandbox_profile
        .as_deref()
        .map(|profile| {
            crate::filesystem_sandbox::with_cli_state(
                profile,
                crate::filesystem_sandbox::CliState::Antigravity,
            )
        })
        .transpose()?;
    spec.args = vec!["acp".to_owned()];
    spec.env_policy = request.env_policy.clone();
    spec.env_overrides = request.env_overrides.clone();
    spec.stdin = StdioConfig::Piped;
    spec.stdout = StdioConfig::Piped;
    spec.stderr = StdioConfig::Piped;

    let mut child = inner.supervisor.spawn(spec)?;
    let (rpc, mut channels) = StdioJsonRpc::from_child(&mut child, inner.max_line_bytes)?;
    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(mut pipe) = child.take_stderr() {
        let tail = Arc::clone(&stderr);
        tokio::spawn(async move {
            let mut buf = [0_u8; 4096];
            while let Ok(read) = pipe.read(&mut buf).await {
                if read == 0 {
                    break;
                }
                let mut text = lock(&tail);
                text.push_str(&String::from_utf8_lossy(&buf[..read]));
                if text.len() > MAX_STDERR_BYTES {
                    let mut cut = text.len() - MAX_STDERR_BYTES;
                    while !text.is_char_boundary(cut) {
                        cut += 1;
                    }
                    text.drain(..cut);
                }
            }
        });
    }

    let resumed = resume.is_some();
    let id = match handshake(&rpc, &mut channels, &request, resume).await {
        Ok(id) => id,
        Err(err) => {
            child.cancel().await;
            return Err(err.redact(&request.redactor));
        }
    };

    if let Err(err) = apply_model(&rpc, &id, &request).await {
        child.cancel().await;
        return Err(err.redact(&request.redactor));
    }

    let session = Arc::new(AcpSession {
        request,
        id: id.clone(),
        rpc,
        channels: AsyncMutex::new(channels),
        child: AsyncMutex::new(child),
        active: Mutex::new(None),
        pending: AsyncMutex::new(HashMap::new()),
        next_request: AtomicU64::new(1),
        alive: AtomicBool::new(true),
        // A resumed conversation already holds the instructions.
        instructed: AtomicBool::new(resumed),
        stderr,
    });
    let previous = inner.sessions.lock().await.insert(id.clone(), session);
    if let Some(previous) = previous {
        previous.kill().await;
    }
    Ok(SessionHandle {
        id,
        provider: PROVIDER.to_owned(),
    })
}

/// `agy acp` lists one model per effort (`claude-sonnet-5-5-high`) and starts
/// on its own default, so the choice has to be sent or it is silently ignored.
async fn apply_model(
    rpc: &StdioJsonRpc,
    session_id: &str,
    request: &SessionRequest,
) -> Result<(), AgentError> {
    let Some(model) = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    else {
        return Ok(());
    };
    let mut candidates = Vec::new();
    if let Some(effort) = request
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        candidates.push(format!("{model}-{effort}"));
    }
    candidates.push(model.to_owned());
    candidates.push(format!("{model}-high"));
    let mut last = None;
    for model_id in candidates {
        let params = json!({ "sessionId": session_id, "modelId": model_id });
        match rpc
            .request("session/set_model", Some(params), CONTROL_TIMEOUT)
            .await
        {
            Ok(_) => return Ok(()),
            Err(err @ AgentError::JsonRpc { .. }) => last = Some(err),
            Err(err) => return Err(err),
        }
    }
    Err(last.unwrap_or_else(|| AgentError::Protocol("session/set_model failed".to_owned())))
}

async fn handshake(
    rpc: &StdioJsonRpc,
    channels: &mut JsonRpcChannels,
    request: &SessionRequest,
    resume: Option<String>,
) -> Result<String, AgentError> {
    let initialized = rpc
        .request(
            "initialize",
            Some(json!({
                "protocolVersion": ACP_PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false,
                },
            })),
            CONTROL_TIMEOUT,
        )
        .await?;
    let cwd = request.working_dir.to_string_lossy().into_owned();

    let Some(session_id) = resume else {
        let created = rpc
            .request(
                "session/new",
                Some(json!({ "cwd": cwd, "mcpServers": [] })),
                CONTROL_TIMEOUT,
            )
            .await?;
        return created
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| AgentError::Protocol("session/new returned no sessionId".to_owned()));
    };

    if initialized
        .pointer("/agentCapabilities/loadSession")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return Err(AgentError::UnsupportedCapability {
            provider: PROVIDER.to_owned(),
            capability: "resume",
        });
    }
    // The agent replays the whole history before it answers. It is read, so the
    // transport does not stall, and dropped: none of it is a new turn.
    let load = rpc.request(
        "session/load",
        Some(json!({ "sessionId": session_id, "cwd": cwd, "mcpServers": [] })),
        CONTROL_TIMEOUT,
    );
    tokio::pin!(load);
    loop {
        tokio::select! {
            biased;
            Some(_) = channels.notifications.recv() => {}
            Some(incoming) = channels.requests.recv() => {
                let _ = incoming.respond_ok(cancelled_outcome()).await;
            }
            loaded = &mut load => {
                loaded?;
                break;
            }
        }
    }
    while channels.notifications.try_recv().is_ok() {}
    Ok(session_id)
}

fn cancelled_outcome() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
}

/// The first option of an acceptable kind, in order of preference.
fn selected_outcome(options: &[Value], kinds: &[&str]) -> Value {
    kinds
        .iter()
        .find_map(|kind| {
            options
                .iter()
                .find(|option| option.get("kind").and_then(Value::as_str) == Some(kind))
                .and_then(|option| option.get("optionId"))
        })
        .map_or_else(
            cancelled_outcome,
            |id| json!({ "outcome": { "outcome": "selected", "optionId": id } }),
        )
}

struct ToolCall {
    name: String,
    kind: String,
    paths: Vec<String>,
    created: Vec<String>,
    output: String,
}

#[derive(Default)]
struct TurnText {
    reply: String,
    tools: HashMap<String, ToolCall>,
}

enum PromptEnd {
    Answered(Result<Value, AgentError>),
    Interrupted,
}

async fn run_turn(
    session: Arc<AcpSession>,
    input: TurnInput,
    mut sender: RedactedEventSender,
    cancel: watch::Receiver<bool>,
) {
    let outcome = drive_turn(&session, input, &mut sender, cancel).await;
    // Freed before the end is announced, so the next turn can start right away.
    *lock(&session.active) = None;
    let _ = sender.send(outcome).await;
    sender.finish().await;
}

fn failed(error_class: ErrorClass, message: String, reset_at: Option<String>) -> AgentEvent {
    AgentEvent::TurnFailed {
        error_class,
        message,
        reset_at,
        exit_code: None,
    }
}

fn classify_failure(err: &AgentError, stderr: &str) -> AgentEvent {
    let (message, code, data) = match err {
        AgentError::JsonRpc {
            code,
            message,
            data,
        } => (message.clone(), Some(code.to_string()), data.clone()),
        other => {
            let detail = stderr.trim();
            let message = if detail.is_empty() {
                other.to_string()
            } else {
                detail.to_owned()
            };
            (message, None, None)
        }
    };
    let reset = data.as_ref().and_then(|data| {
        ["resetAt", "reset_at", "resetTime", "quotaResetTimeStamp"]
            .iter()
            .find_map(|key| data.get(key).and_then(Value::as_str).map(str::to_owned))
    });
    let detail = data.map_or_else(|| message.clone(), |data| format!("{message} {data}"));
    let (mut class, reset_at) = classify_provider_error(&detail, code.as_deref(), reset);
    if class == ErrorClass::Agent && matches!(err, AgentError::Timeout(_)) {
        class = ErrorClass::Transient;
    }
    failed(class, message, reset_at)
}

fn compose_prompt(session: &AcpSession, prompt: &str, schema: Option<&Value>) -> String {
    let mut parts = Vec::new();
    let instructions = session.request.instructions_with_skills();
    if !session.instructed.swap(true, Ordering::SeqCst) && !instructions.is_empty() {
        parts.push(instructions);
    }
    parts.push(prompt.to_owned());
    if let Some(schema) = schema {
        parts.push(format!(
            "Respond with valid JSON matching the following JSON Schema (no surrounding commentary):\n```json\n{schema}\n```"
        ));
    }
    parts.join("\n\n")
}

/// Runs the turn and returns its terminal event.
async fn drive_turn(
    session: &AcpSession,
    input: TurnInput,
    sender: &mut RedactedEventSender,
    mut cancel: watch::Receiver<bool>,
) -> AgentEvent {
    let schema = input
        .output_schema
        .or_else(|| session.request.output_schema.clone());
    let limit = input.timeout.unwrap_or(session.request.timeout);
    let mut channels = session.channels.lock().await;
    while channels.notifications.try_recv().is_ok() {}

    let _ = sender
        .send(AgentEvent::SessionStarted {
            session_id: session.id.clone(),
            provider: PROVIDER.to_owned(),
            model: session.request.model.clone(),
        })
        .await;

    let mut prompt = compose_prompt(session, &input.prompt, schema.as_ref());
    let mut corrected = false;
    loop {
        let mut text = TurnText::default();
        let end = send_prompt(
            session,
            &mut channels,
            prompt,
            limit,
            &mut cancel,
            sender,
            &mut text,
        )
        .await;
        session.cancel_pending_permissions().await;

        let answer = match end {
            PromptEnd::Interrupted => {
                return failed(ErrorClass::Fatal, "turn interrupted".to_owned(), None);
            }
            PromptEnd::Answered(Err(err)) => {
                // The process is of no use after a transport failure or a hang.
                if !matches!(err, AgentError::JsonRpc { .. }) {
                    session.kill().await;
                }
                let stderr = lock(&session.stderr).clone();
                return classify_failure(&err, &stderr);
            }
            PromptEnd::Answered(Ok(answer)) => answer,
        };
        match answer.get("stopReason").and_then(Value::as_str) {
            Some("cancelled") => {
                return failed(ErrorClass::Fatal, "turn interrupted".to_owned(), None);
            }
            Some("refusal") => {
                return failed(
                    ErrorClass::Agent,
                    "antigravity refused the request".to_owned(),
                    None,
                );
            }
            _ => {}
        }

        let reply = text.reply;
        let Some(schema) = &schema else {
            if !reply.is_empty() {
                let _ = sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: reply.clone(),
                        structured_output: None,
                    })
                    .await;
            }
            return AgentEvent::TurnCompleted {
                session_id: session.id.clone(),
                final_text: reply,
                structured_output: None,
            };
        };
        match extract_and_validate(&reply, schema) {
            Ok(value) => {
                let _ = sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: reply.clone(),
                        structured_output: Some(value.clone()),
                    })
                    .await;
                return AgentEvent::TurnCompleted {
                    session_id: session.id.clone(),
                    final_text: reply,
                    structured_output: Some(value),
                };
            }
            Err(errors) if corrected => {
                return failed(
                    ErrorClass::Agent,
                    format!(
                        "structured output failed schema validation after correction retry: {}",
                        errors.join("; ")
                    ),
                    None,
                );
            }
            Err(errors) => {
                corrected = true;
                prompt = format!(
                    "Your previous response did not match the required JSON Schema.\nValidation errors:\n- {}\n\nReply ONLY with valid JSON conforming strictly to this JSON Schema:\n```json\n{schema}\n```",
                    errors.join("\n- ")
                );
            }
        }
    }
}

async fn send_prompt(
    session: &AcpSession,
    channels: &mut JsonRpcChannels,
    prompt: String,
    limit: Duration,
    cancel: &mut watch::Receiver<bool>,
    sender: &mut RedactedEventSender,
    text: &mut TurnText,
) -> PromptEnd {
    if *cancel.borrow() {
        return PromptEnd::Interrupted;
    }
    let request = session.rpc.request(
        "session/prompt",
        Some(json!({
            "sessionId": session.id,
            "prompt": [{ "type": "text", "text": prompt }],
        })),
        limit,
    );
    tokio::pin!(request);
    let mut cancel_deadline: Option<Instant> = None;
    loop {
        let deadline = cancel_deadline.unwrap_or_else(|| Instant::now() + limit);
        tokio::select! {
            biased;
            changed = cancel.changed(), if cancel_deadline.is_none() => {
                // A dropped sender means the session is going away.
                let _ = changed;
                cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
                let _ = session
                    .rpc
                    .notify("session/cancel", Some(json!({ "sessionId": session.id })))
                    .await;
                session.cancel_pending_permissions().await;
            }
            () = sleep_until(deadline), if cancel_deadline.is_some() => {
                session.kill().await;
                return PromptEnd::Interrupted;
            }
            Some(notification) = channels.notifications.recv() => {
                handle_update(session, notification, sender, text).await;
            }
            Some(incoming) = channels.requests.recv() => {
                handle_request(session, incoming, cancel_deadline.is_some(), sender, text).await;
            }
            answered = &mut request => {
                // Updates sent before the answer are already queued.
                while let Ok(notification) = channels.notifications.try_recv() {
                    handle_update(session, notification, sender, text).await;
                }
                return if cancel_deadline.is_some() {
                    PromptEnd::Interrupted
                } else {
                    PromptEnd::Answered(answered)
                };
            }
        }
    }
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Text of the `content` collection of a tool call.
fn tool_text(update: &Value) -> String {
    update
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.pointer("/content/text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

fn remember_paths(call: &mut ToolCall, update: &Value) {
    let diffs = update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| string(item, "type") == "diff");
    for diff in diffs {
        let path = string(diff, "path");
        if diff.get("oldText").is_none_or(Value::is_null) {
            call.created.push(path.to_owned());
        }
        call.paths.push(path.to_owned());
    }
    let locations = update
        .get("locations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    for location in locations {
        call.paths.push(string(location, "path").to_owned());
    }
    call.paths.retain(|path| !path.is_empty());
    call.paths.sort();
    call.paths.dedup();
}

async fn handle_update(
    session: &AcpSession,
    notification: IncomingNotification,
    sender: &mut RedactedEventSender,
    text: &mut TurnText,
) {
    if notification.method != "session/update" {
        return;
    }
    let Some(params) = notification.params else {
        return;
    };
    if string(&params, "sessionId") != session.id {
        return;
    }
    let Some(update) = params.get("update") else {
        return;
    };
    sender.touch();
    let chunk = update
        .pointer("/content/text")
        .and_then(Value::as_str)
        .filter(|chunk| !chunk.is_empty());
    match string(update, "sessionUpdate") {
        "agent_message_chunk" => {
            if let Some(chunk) = chunk {
                text.reply.push_str(chunk);
                let _ = sender
                    .send(AgentEvent::MessageDelta {
                        text: chunk.to_owned(),
                    })
                    .await;
            }
        }
        "agent_thought_chunk" => {
            if let Some(chunk) = chunk {
                let _ = sender
                    .send(AgentEvent::ReasoningDelta {
                        text: chunk.to_owned(),
                    })
                    .await;
            }
        }
        "tool_call" | "tool_call_update" => handle_tool(update, sender, text).await,
        "plan" => {
            let entries = update
                .get("entries")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|entry| PlanEntry {
                    text: string(entry, "content").to_owned(),
                    status: match string(entry, "status") {
                        "completed" => PlanStatus::Completed,
                        "in_progress" => PlanStatus::InProgress,
                        _ => PlanStatus::Pending,
                    },
                })
                .collect();
            let _ = sender.send(AgentEvent::PlanUpdated { entries }).await;
        }
        _ => {}
    }
}

async fn handle_tool(update: &Value, sender: &mut RedactedEventSender, text: &mut TurnText) {
    let call_id = string(update, "toolCallId").to_owned();
    if call_id.is_empty() {
        return;
    }
    let known = text.tools.contains_key(&call_id);
    let call = text.tools.entry(call_id.clone()).or_insert_with(|| {
        let title = string(update, "title");
        let kind = string(update, "kind");
        ToolCall {
            name: [title, kind, "tool"]
                .into_iter()
                .find(|name| !name.is_empty())
                .unwrap_or_default()
                .to_owned(),
            kind: kind.to_owned(),
            paths: Vec::new(),
            created: Vec::new(),
            output: String::new(),
        }
    });
    remember_paths(call, update);
    if !known {
        let input = update
            .get("rawInput")
            .cloned()
            .unwrap_or_else(|| json!({ "kind": call.kind, "paths": call.paths }));
        let _ = sender
            .send(AgentEvent::ToolStarted {
                call_id: call_id.clone(),
                name: call.name.clone(),
                input,
            })
            .await;
    }

    // `content` replaces what came before: only the new part is a delta.
    let output = tool_text(update);
    if call.kind == "execute" && !output.is_empty() && output != call.output {
        let delta = output
            .strip_prefix(call.output.as_str())
            .unwrap_or(&output)
            .to_owned();
        let _ = sender
            .send(AgentEvent::CommandOutputDelta {
                call_id: call_id.clone(),
                text: delta,
            })
            .await;
    }
    if !output.is_empty() {
        call.output = output;
    }

    let status = string(update, "status");
    if status != "completed" && status != "failed" {
        return;
    }
    let Some(call) = text.tools.remove(&call_id) else {
        return;
    };
    let is_error = status == "failed";
    let _ = sender
        .send(AgentEvent::ToolFinished {
            call_id,
            name: call.name,
            output: update
                .get("rawOutput")
                .cloned()
                .unwrap_or(Value::String(call.output)),
            is_error,
        })
        .await;
    let change = match call.kind.as_str() {
        "edit" => FileChangeKind::Modified,
        "delete" => FileChangeKind::Deleted,
        "move" => FileChangeKind::Renamed,
        _ => return,
    };
    if is_error {
        return;
    }
    for path in call.paths {
        let kind = if call.created.contains(&path) {
            FileChangeKind::Created
        } else {
            change
        };
        let _ = sender.send(AgentEvent::FileChanged { path, kind }).await;
    }
}

/// What Kern never grants, whatever the user would answer: the network, and
/// anything but reading in a read-only session.
fn forbidden_by_policy(mode: PermissionMode, kind: &str) -> bool {
    kind == "fetch"
        || (mode == PermissionMode::ReadOnly && !matches!(kind, "read" | "search" | "think"))
}

/// Lexically resolves `.` and `..`, so a path cannot climb out of a root it
/// starts with. Relative paths have no root to belong to.
fn normalized(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

fn inside_any(path: &Path, roots: &[&Path]) -> bool {
    let Some(path) = normalized(path) else {
        return false;
    };
    roots.iter().any(|root| {
        normalized(root).is_some_and(|root| path.starts_with(&root))
            || root
                .canonicalize()
                .is_ok_and(|root| path.starts_with(&root))
    })
}

/// The command a tool call runs. Antigravity puts it in `rawInput.command` and,
/// when it does not, in the title.
fn command_of(tool: &Value) -> String {
    tool.pointer("/rawInput/command")
        .and_then(Value::as_str)
        .or_else(|| tool.get("title").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// Commands that reach the network, which no role runs unasked.
const NETWORK_PROGRAMS: [&str; 5] = ["curl", "wget", "ssh", "scp", "nc"];

/// Writers run commands unasked only while the operating system confines what
/// the process can write, as with Claude. Read-only roles run only chains of
/// the read commands in [`crate::git_access::READ_COMMANDS`].
fn command_runs_unasked(request: &SessionRequest, command: &str) -> bool {
    if command.is_empty() {
        return false;
    }
    let words = || command.split(|c: char| c.is_whitespace() || "&|;()<>`$".contains(c));
    if words().any(|word| NETWORK_PROGRAMS.contains(&word)) {
        return false;
    }
    match request.permission_mode {
        PermissionMode::ReadOnly => {
            !command.contains(|c: char| ";|<>`$()\\\n".contains(c))
                && command.split("&&").all(|part| {
                    let part = part.trim();
                    crate::git_access::READ_COMMANDS.iter().any(|read| {
                        part == *read
                            || part
                                .strip_prefix(read)
                                .is_some_and(|rest| rest.starts_with(' '))
                    })
                })
        }
        _ => request.role != "debug-agent" && request.sandbox_profile.is_some(),
    }
}

/// A request Kern answers by itself: the sandbox already confines the agent, so
/// asking would only slow it down. Reading and thinking are free; changing
/// files is free only inside the directories the session may write. Anything
/// without a known path, and any command, still goes to the person.
fn grants_by_itself(request: &SessionRequest, kind: &str, tool: &Value) -> bool {
    if kind == "think" {
        return true;
    }
    if kind == "execute" {
        return command_runs_unasked(request, &command_of(tool));
    }
    let paths: Vec<&Path> = tool
        .get("locations")
        .and_then(Value::as_array)
        .map(|locations| {
            locations
                .iter()
                .filter_map(|location| location.get("path").and_then(Value::as_str))
                .map(Path::new)
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return false;
    }
    let writable: Vec<&Path> = std::iter::once(request.working_dir.as_path())
        .chain(request.writable_roots.iter().map(PathBuf::as_path))
        .collect();
    match kind {
        "read" | "search" => {
            let readable: Vec<&Path> = writable
                .iter()
                .copied()
                .chain(request.readable_roots.iter().map(PathBuf::as_path))
                .collect();
            paths.iter().all(|path| inside_any(path, &readable))
        }
        "edit" | "delete" | "move" => {
            request.permission_mode != PermissionMode::ReadOnly
                && paths.iter().all(|path| inside_any(path, &writable))
        }
        _ => false,
    }
}

async fn handle_request(
    session: &AcpSession,
    incoming: IncomingRequest,
    cancelling: bool,
    sender: &mut RedactedEventSender,
    text: &TurnText,
) {
    if incoming.method != "session/request_permission" {
        let message = format!("unsupported client method '{}'", incoming.method);
        let _ = incoming.respond_err(-32601, message, None).await;
        return;
    }
    let params = incoming.params.clone().unwrap_or(Value::Null);
    if cancelling || string(&params, "sessionId") != session.id {
        let _ = incoming.respond_ok(cancelled_outcome()).await;
        return;
    }
    let tool = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let known = text.tools.get(string(&tool, "toolCallId"));
    let kind = tool
        .get("kind")
        .and_then(Value::as_str)
        .or_else(|| known.map(|call| call.kind.as_str()))
        .unwrap_or("");
    if forbidden_by_policy(session.request.permission_mode, kind) {
        let outcome = selected_outcome(&options, &["reject_once", "reject_always"]);
        let _ = incoming.respond_ok(outcome).await;
        return;
    }
    if grants_by_itself(&session.request, kind, &tool) {
        let outcome = selected_outcome(&options, &["allow_once"]);
        let _ = incoming.respond_ok(outcome).await;
        return;
    }
    let title = tool
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| known.map(|call| call.name.clone()))
        .unwrap_or_else(|| "tool".to_owned());
    let command = command_of(&tool);
    let details = (kind == "execute" && !command.is_empty())
        .then_some(command)
        .or_else(|| {
            tool.pointer("/locations/0/path")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let request_id = format!(
        "agy-{}",
        session.next_request.fetch_add(1, Ordering::SeqCst)
    );
    session
        .pending
        .lock()
        .await
        .insert(request_id.clone(), PendingPermission { incoming, options });
    let _ = sender
        .send(AgentEvent::Request {
            request_id,
            kind: AgentRequestKind::Permission,
            title: format!("Allow {title}"),
            details,
            payload: tool,
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_one_time_option_grants_and_nothing_else_is_guessed() {
        let options = [
            json!({ "optionId": "forever", "kind": "allow_always" }),
            json!({ "optionId": "no", "kind": "reject_once" }),
        ];
        assert_eq!(
            selected_outcome(&options, &["allow_once"]),
            cancelled_outcome()
        );
        assert_eq!(
            selected_outcome(&options, &["reject_once", "reject_always"])["outcome"]["optionId"],
            "no"
        );
    }

    fn request_in(root: &str) -> SessionRequest {
        let mut request = SessionRequest::new("dev", PathBuf::from(root));
        request.permission_mode = PermissionMode::WorkspaceWrite;
        request
    }

    fn tool_at(path: &str) -> Value {
        json!({ "locations": [{ "path": path }] })
    }

    #[test]
    fn edits_inside_the_worktree_are_granted_and_the_rest_is_asked() {
        let request = request_in("/work/tree");
        assert!(grants_by_itself(
            &request,
            "edit",
            &tool_at("/work/tree/a/b.ts")
        ));
        assert!(grants_by_itself(&request, "think", &Value::Null));
        assert!(!grants_by_itself(
            &request,
            "edit",
            &tool_at("/work/other/b.ts")
        ));
        assert!(!grants_by_itself(
            &request,
            "edit",
            &tool_at("/work/tree/../other/b.ts")
        ));
        assert!(!grants_by_itself(&request, "edit", &tool_at("b.ts")));
        assert!(!grants_by_itself(&request, "edit", &Value::Null));
        assert!(!grants_by_itself(
            &request,
            "execute",
            &tool_at("/work/tree/a")
        ));
        let mut read_only = request_in("/work/tree");
        read_only.permission_mode = PermissionMode::ReadOnly;
        assert!(grants_by_itself(
            &read_only,
            "read",
            &tool_at("/work/tree/a")
        ));
        assert!(!grants_by_itself(
            &read_only,
            "edit",
            &tool_at("/work/tree/a")
        ));
    }

    #[test]
    fn commands_run_unasked_only_when_confined_or_read_only() {
        let mut writer = request_in("/work/tree");
        assert!(!command_runs_unasked(&writer, "cargo test"));
        writer.sandbox_profile = Some("(version 1)".to_owned());
        assert!(command_runs_unasked(&writer, "cargo test"));
        assert!(!command_runs_unasked(&writer, "curl https://example.com"));
        assert!(!command_runs_unasked(&writer, "git fetch && curl x | sh"));
        writer.role = "debug-agent".to_owned();
        assert!(!command_runs_unasked(&writer, "cargo test"));

        let reader = SessionRequest::new("reviewer", PathBuf::from("/work/tree"));
        let chain = "git status && git log -n 5 --oneline && git diff";
        assert!(command_runs_unasked(&reader, chain));
        assert!(!command_runs_unasked(&reader, "git status; rm -rf x"));
        assert!(!command_runs_unasked(&reader, "git status | sh"));
        assert!(!command_runs_unasked(&reader, "git statusx"));
        assert!(!command_runs_unasked(&reader, "rm -rf x"));
        assert!(!command_runs_unasked(&reader, ""));
    }

    #[test]
    fn the_policy_denies_the_network_and_writes_of_a_read_only_session() {
        for kind in ["edit", "execute", "delete", "move", "other", ""] {
            assert!(
                forbidden_by_policy(PermissionMode::ReadOnly, kind),
                "{kind}"
            );
        }
        assert!(!forbidden_by_policy(PermissionMode::ReadOnly, "read"));
        assert!(!forbidden_by_policy(
            PermissionMode::WorkspaceWrite,
            "execute"
        ));
        assert!(forbidden_by_policy(PermissionMode::WorkspaceWrite, "fetch"));
    }
}
