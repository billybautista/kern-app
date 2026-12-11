//! Codex (`codex app-server`) live-session [`AgentProvider`] adapter over
//! [`StdioJsonRpc`].
//!
//! Performs the `initialize` -> `initialized` handshake, opens or resumes a
//! thread (`thread/start` / `thread/resume`) with role-based sandbox and
//! `shell_environment_policy` isolation, runs live multi-turn interactions
//! (`turn/start`, `turn/steer`, `turn/interrupt`), bridges incoming command and
//! file-change approval requests to [`AgentEvent::Request`] / `respond_to_request`,
//! validates structured outputs against `outputSchema`, redacts all events via
//! [`RedactedEventSender`], and cleans up the full child process group on close/drop.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;
use ulid::Ulid;

use crate::contract::{
    AgentProvider, AgentRequestDecision, AgentRequestResponse, BoxFuture, PermissionMode,
    ProviderCapabilities, ProviderModel, ProviderStatus, SessionHandle, SessionId, SessionRequest,
    TurnInput, TurnStream,
};
use crate::error::{AgentError, ErrorClass};
use crate::events::{
    AgentEvent, AgentRequestKind, FileChangeKind, MessageRole, PlanEntry, PlanStatus,
    RedactedEventSender,
};
use crate::model_discovery::{ModelCatalog, discover_codex_models, fallback_model};
use crate::provider_status_check::{classify_provider_error, run_passive_status};
use crate::schema::extract_strict_and_validate;
use crate::supervisor::{ProcessSupervisor, SpawnSpec, StdioConfig, SupervisedChild};
use crate::transport::{
    DEFAULT_MAX_LINE_BYTES, IncomingNotification, IncomingRequest, JsonRpcChannels, StdioJsonRpc,
};

/// Default executable name for Codex CLI.
pub const DEFAULT_CODEX_BINARY: &str = "codex";

const RPC_CONTROL_TIMEOUT: Duration = Duration::from_secs(15);

/// Pure sandbox and environment configuration derived from a [`SessionRequest`]
/// for a Codex `app-server` thread.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexThreadConfig {
    pub sandbox: String,
    pub approval_policy: String,
    pub writable_roots: Vec<PathBuf>,
    pub sandbox_policy: Value,
    pub shell_environment_policy: Value,
    pub config: Value,
}

/// Builds the Codex thread sandbox, `sandboxPolicy`, and `shell_environment_policy`
/// from `request` according to [`PermissionMode`] and [`kern_core::EnvPolicy`].
///
/// `project_doc_max_bytes: 0` keeps Codex from reading `AGENTS.md` on its own:
/// Kern writes the rules of every repository into the instructions
/// (`repo_context`), the same for every provider, and they would come twice.
pub fn build_codex_thread_config(request: &SessionRequest) -> CodexThreadConfig {
    let mut allowed_names: BTreeSet<String> = BTreeSet::new();
    for var in &request.env_policy.minimal_vars {
        allowed_names.insert(var.clone());
    }
    for var in &request.env_policy.allowed_vars {
        allowed_names.insert(var.clone());
    }
    let include_only: Vec<String> = allowed_names.into_iter().collect();

    let mut filtered_set: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in &request.env_overrides {
        if request.env_policy.is_permitted(k) {
            filtered_set.insert(k.clone(), v.clone());
        }
    }

    let shell_environment_policy = json!({
        "inherit": "none",
        "include_only": include_only,
        "set": filtered_set,
    });

    if request.sandbox_profile.is_some() {
        // Seatbelt is applied to the app-server and inherited by its tools.
        // Asking Codex to apply Seatbelt again would fail on macOS.
        return CodexThreadConfig {
            sandbox: "danger-full-access".to_owned(),
            approval_policy: "on-request".to_owned(),
            writable_roots: request.writable_roots.clone(),
            sandbox_policy: json!({ "type": "externalSandbox", "networkAccess": "enabled" }),
            config: json!({
                "shell_environment_policy": shell_environment_policy,
                "project_doc_max_bytes": 0,
            }),
            shell_environment_policy,
        };
    }

    match request.permission_mode {
        PermissionMode::ReadOnly => {
            let sandbox_policy = json!({
                "type": "readOnly"
            });
            let config = json!({
                "shell_environment_policy": shell_environment_policy,
                "project_doc_max_bytes": 0,
            });
            CodexThreadConfig {
                sandbox: "read-only".to_owned(),
                approval_policy: "on-request".to_owned(),
                writable_roots: Vec::new(),
                sandbox_policy,
                shell_environment_policy,
                config,
            }
        }
        PermissionMode::WorkspaceWrite => {
            let writable_roots: Vec<PathBuf> = if request.writable_roots.is_empty() {
                vec![request.working_dir.clone()]
            } else {
                request.writable_roots.clone()
            };
            let root_strings: Vec<String> = writable_roots
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let sandbox_policy = json!({
                "type": "workspaceWrite",
                "writableRoots": root_strings,
                "networkAccess": true,
            });
            let config = json!({
                "shell_environment_policy": shell_environment_policy,
                "project_doc_max_bytes": 0,
                "sandbox_workspace_write": {
                    "writable_roots": root_strings,
                    "network_access": true,
                },
            });
            CodexThreadConfig {
                sandbox: "workspace-write".to_owned(),
                approval_policy: "on-request".to_owned(),
                writable_roots,
                sandbox_policy,
                shell_environment_policy,
                config,
            }
        }
    }
}

struct ActiveCodexTurn {
    turn_seq: u64,
    sender: RedactedEventSender,
    turn_id: Option<String>,
    expected_schema: Option<Value>,
    session_started_emitted: bool,
    accumulated_text: String,
    /// Text and summary streamed in parts that no completed item closed yet.
    streamed_text: bool,
    streamed_reasoning: bool,
    last_message: Option<String>,
    final_text: Option<String>,
    done_tx: watch::Sender<bool>,
}

struct CodexSessionState {
    request: SessionRequest,
    thread_config: CodexThreadConfig,
    thread_id: String,
    rpc: StdioJsonRpc,
    child: Arc<AsyncMutex<SupervisedChild>>,
    active_turn: Arc<AsyncMutex<Option<ActiveCodexTurn>>>,
    next_turn_seq: AtomicU64,
    pending_approvals: Arc<AsyncMutex<HashMap<String, IncomingRequest>>>,
    alive: Arc<AtomicBool>,
    pump_task: JoinHandle<()>,
}

impl CodexSessionState {
    async fn shutdown(mut self) {
        self.alive.store(false, Ordering::SeqCst);
        {
            let mut child = self.child.lock().await;
            child.cancel().await;
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut self.pump_task).await;
        self.pump_task.abort();
        self.pending_approvals.lock().await.clear();
        if let Some(mut turn) = self.active_turn.lock().await.take() {
            let _ = turn
                .sender
                .send(AgentEvent::TurnFailed {
                    error_class: ErrorClass::Fatal,
                    message: "session closed".to_owned(),
                    reset_at: None,
                    exit_code: None,
                })
                .await;
            turn.sender.finish().await;
            let _ = turn.done_tx.send(true);
        }
    }
}

impl Drop for CodexSessionState {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.pump_task.abort();
    }
}

struct CodexProviderInner {
    binary: PathBuf,
    supervisor: ProcessSupervisor,
    max_line_bytes: usize,
    sessions: AsyncMutex<HashMap<SessionId, CodexSessionState>>,
    catalog: ModelCatalog,
}

/// [`AgentProvider`] implementation backed by `codex app-server` over [`StdioJsonRpc`].
#[derive(Clone)]
pub struct CodexProvider {
    inner: Arc<CodexProviderInner>,
}

impl Default for CodexProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CodexProvider {
    /// Creates a `CodexProvider` using `codex` from `PATH`.
    pub fn new() -> Self {
        Self::with_binary(DEFAULT_CODEX_BINARY)
    }

    /// Creates a `CodexProvider` using a custom executable path (tests and `debug-agent --binary`).
    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(CodexProviderInner {
                binary: binary.into(),
                supervisor: ProcessSupervisor::new(),
                max_line_bytes: DEFAULT_MAX_LINE_BYTES,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    /// Overrides the [`ProcessSupervisor`] used to spawn Codex processes.
    pub fn with_supervisor(self, supervisor: ProcessSupervisor) -> Self {
        Self {
            inner: Arc::new(CodexProviderInner {
                binary: self.inner.binary.clone(),
                supervisor,
                max_line_bytes: self.inner.max_line_bytes,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    /// Overrides the per-line byte limit on Codex's stdio JSON-RPC stream.
    pub fn with_max_line_bytes(self, max_line_bytes: usize) -> Self {
        Self {
            inner: Arc::new(CodexProviderInner {
                binary: self.inner.binary.clone(),
                supervisor: self.inner.supervisor.clone(),
                max_line_bytes: max_line_bytes.max(1),
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    pub fn supervisor(&self) -> &ProcessSupervisor {
        &self.inner.supervisor
    }
}

impl AgentProvider for CodexProvider {
    fn id(&self) -> &str {
        "codex"
    }

    fn display_name(&self) -> &str {
        "Codex"
    }

    fn models(&self) -> Vec<ProviderModel> {
        self.inner.catalog.models_or(|| {
            vec![
                fallback_model("gpt-6.2-sol", "GPT-6.2-Sol", true),
                fallback_model("gpt-6-luna", "GPT-6-Luna", false),
            ]
        })
    }

    fn refresh_models(&self) -> BoxFuture<'_, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if inner.catalog.claim_refresh()
                && let Ok(models) = discover_codex_models(&inner.binary, &inner.supervisor).await
            {
                inner.catalog.store(models);
            }
        })
    }

    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            Ok(run_passive_status(
                &inner.binary,
                &inner.supervisor,
                &["--version"],
                &["login", "status"],
            )
            .await)
        })
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            live_session: true,
            resume: true,
            structured_output: true,
            steer: true,
            interrupt: true,
            interactive_permissions: true,
            token_usage: true,
            cost: false,
        }
    }

    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { launch_codex_session(&inner, request, None).await })
    }

    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { launch_codex_session(&inner, request, Some(session_id)).await })
    }

    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let (
                rpc,
                thread_id,
                sandbox_policy,
                effort,
                active_turn_slot,
                effective_schema,
                effective_timeout,
                turn_seq,
                mut done_rx,
                stream,
            ) = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;

                if !state.alive.load(Ordering::SeqCst) {
                    return Err(AgentError::TransportClosed(
                        "codex app-server process is no longer running".to_owned(),
                    ));
                }

                let effective_schema = input
                    .output_schema
                    .clone()
                    .or_else(|| state.request.output_schema.clone());
                let effective_timeout = input.timeout.unwrap_or(state.request.timeout);
                let turn_seq = state.next_turn_seq.fetch_add(1, Ordering::SeqCst) + 1;
                let (done_tx, done_rx) = watch::channel(false);
                let (sender, stream) =
                    RedactedEventSender::channel(state.request.redactor.clone(), 64);

                {
                    let mut turn_guard = state.active_turn.lock().await;
                    if turn_guard.is_some() {
                        return Err(AgentError::TurnAlreadyActive(session_id.clone()));
                    }
                    *turn_guard = Some(ActiveCodexTurn {
                        turn_seq,
                        sender,
                        turn_id: None,
                        expected_schema: effective_schema.clone(),
                        session_started_emitted: false,
                        accumulated_text: String::new(),
                        streamed_text: false,
                        streamed_reasoning: false,
                        last_message: None,
                        final_text: None,
                        done_tx,
                    });
                }

                (
                    state.rpc.clone(),
                    state.thread_id.clone(),
                    state.thread_config.sandbox_policy.clone(),
                    state.request.effort.clone(),
                    Arc::clone(&state.active_turn),
                    effective_schema,
                    effective_timeout,
                    turn_seq,
                    done_rx,
                    stream,
                )
            };

            let mut params = Map::new();
            params.insert("threadId".to_owned(), Value::String(thread_id.clone()));
            params.insert(
                "input".to_owned(),
                json!([{ "type": "text", "text": input.prompt }]),
            );
            params.insert("sandboxPolicy".to_owned(), sandbox_policy);
            if let Some(effort) = effort {
                params.insert("effort".to_owned(), Value::String(effort));
            }
            // OpenAI takes structured output in strict mode only.
            if let Some(schema) = effective_schema {
                params.insert(
                    "outputSchema".to_owned(),
                    crate::schema::strict_output_schema(&schema),
                );
            }

            let start_timeout = effective_timeout.min(RPC_CONTROL_TIMEOUT);
            match rpc
                .request("turn/start", Some(Value::Object(params)), start_timeout)
                .await
            {
                Ok(result) => {
                    if let Some(turn_id) = extract_turn_id(&result) {
                        let mut guard = active_turn_slot.lock().await;
                        if let Some(turn) = guard.as_mut()
                            && turn.turn_seq == turn_seq
                            && turn.turn_id.is_none()
                        {
                            turn.turn_id = Some(turn_id);
                        }
                    }
                }
                Err(err) => {
                    let failed_turn = {
                        let mut guard = active_turn_slot.lock().await;
                        if guard.as_ref().is_some_and(|t| t.turn_seq == turn_seq) {
                            guard.take()
                        } else {
                            None
                        }
                    };
                    if let Some(mut turn) = failed_turn {
                        let msg = err.to_string();
                        let (error_class, reset_at) = classify_provider_error(&msg, None, None);
                        let _ = turn
                            .sender
                            .send(AgentEvent::TurnFailed {
                                error_class,
                                message: msg,
                                reset_at,
                                exit_code: None,
                            })
                            .await;
                        turn.sender.finish().await;
                        let _ = turn.done_tx.send(true);
                    }
                    return Ok(stream);
                }
            }

            // Enforce per-turn timeout. `watch::Receiver::wait_for` observes completions
            // that happened before this task is first polled, and `turn_seq` prevents
            // interrupting any subsequent turn in the same thread.
            let rpc_timeout = rpc.clone();
            let active_turn_timeout = Arc::clone(&active_turn_slot);
            tokio::spawn(async move {
                // Prefer a completion that is already visible. Without `biased`,
                // a timer task that is polled only after both the turn finished
                // and the sleep elapsed can report a timeout at random.
                let timed_out = tokio::select! {
                    biased;
                    () = wait_turn_done(&mut done_rx) => false,
                    () = tokio::time::sleep(effective_timeout) => true,
                };
                if timed_out {
                    let timed_out_turn = {
                        let mut guard = active_turn_timeout.lock().await;
                        if guard.as_ref().is_some_and(|t| t.turn_seq == turn_seq) {
                            guard.take()
                        } else {
                            None
                        }
                    };
                    if let Some(mut turn) = timed_out_turn {
                        let mut int_params = Map::new();
                        int_params.insert("threadId".to_owned(), Value::String(thread_id));
                        if let Some(tid) = turn.turn_id.clone() {
                            int_params.insert("turnId".to_owned(), Value::String(tid));
                        }
                        let _ = rpc_timeout
                            .request(
                                "turn/interrupt",
                                Some(Value::Object(int_params)),
                                Duration::from_secs(2),
                            )
                            .await;
                        let _ = turn
                            .sender
                            .send(AgentEvent::TurnFailed {
                                error_class: ErrorClass::Transient,
                                message: format!(
                                    "codex turn timed out after {effective_timeout:?}"
                                ),
                                reset_at: None,
                                exit_code: None,
                            })
                            .await;
                        turn.sender.finish().await;
                        let _ = turn.done_tx.send(true);
                    }
                }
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
            let (rpc, thread_id, turn_id) = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                if !state.alive.load(Ordering::SeqCst) {
                    return Err(AgentError::TransportClosed(
                        "codex app-server process is no longer running".to_owned(),
                    ));
                }
                let turn_id = state
                    .active_turn
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|t| t.turn_id.clone());
                (state.rpc.clone(), state.thread_id.clone(), turn_id)
            };

            let mut params = Map::new();
            params.insert("threadId".to_owned(), Value::String(thread_id));
            params.insert(
                "input".to_owned(),
                json!([{ "type": "text", "text": message }]),
            );
            if let Some(tid) = turn_id {
                params.insert("expectedTurnId".to_owned(), Value::String(tid));
            }

            let _ = rpc
                .request(
                    "turn/steer",
                    Some(Value::Object(params)),
                    RPC_CONTROL_TIMEOUT,
                )
                .await?;
            Ok(())
        })
    }

    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let (rpc, thread_id, turn_id) = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                if !state.alive.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let turn_id = state
                    .active_turn
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|t| t.turn_id.clone());
                (state.rpc.clone(), state.thread_id.clone(), turn_id)
            };

            let mut params = Map::new();
            params.insert("threadId".to_owned(), Value::String(thread_id));
            if let Some(tid) = turn_id {
                params.insert("turnId".to_owned(), Value::String(tid));
            }

            let _ = rpc
                .request(
                    "turn/interrupt",
                    Some(Value::Object(params)),
                    RPC_CONTROL_TIMEOUT,
                )
                .await?;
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
            let incoming = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                state
                    .pending_approvals
                    .lock()
                    .await
                    .remove(&response.request_id)
            };

            let incoming = incoming.ok_or_else(|| {
                AgentError::InvalidRequest(format!(
                    "no pending codex approval request '{}'",
                    response.request_id
                ))
            })?;

            let decision = match response.decision {
                AgentRequestDecision::Approve | AgentRequestDecision::Answer => "accept",
                AgentRequestDecision::Deny => "decline",
            };

            incoming.respond_ok(json!({ "decision": decision })).await
        })
    }

    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let removed = {
                let mut sessions = inner.sessions.lock().await;
                sessions.remove(&session.id)
            };
            match removed {
                Some(state) => {
                    state.shutdown().await;
                    Ok(())
                }
                None => Err(AgentError::SessionNotFound(session.id)),
            }
        })
    }
}

async fn wait_turn_done(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow_and_update() {
            return;
        }
    }
}

async fn launch_codex_session(
    inner: &CodexProviderInner,
    request: SessionRequest,
    resume_thread_id: Option<String>,
) -> Result<SessionHandle, AgentError> {
    let thread_config = build_codex_thread_config(&request);

    let mut spec = SpawnSpec::new(
        inner.binary.to_string_lossy().into_owned(),
        &request.working_dir,
    );
    spec.sandbox_profile.clone_from(&request.sandbox_profile);
    spec.args = vec!["app-server".to_owned()];
    spec.env_policy = request.env_policy.clone();
    spec.env_overrides = request.env_overrides.clone();
    spec.stdin = StdioConfig::Piped;
    spec.stdout = StdioConfig::Piped;
    spec.stderr = StdioConfig::Piped;

    let mut child = inner.supervisor.spawn(spec)?;
    let (rpc, channels) = StdioJsonRpc::from_child(&mut child, inner.max_line_bytes)?;
    let stderr_pipe = child.take_stderr();
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(err) = stderr_pipe {
            let _ = err.take(256 * 1024).read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let init_params = json!({
        "clientInfo": {
            "name": "kern",
            "title": "Kern",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "capabilities": {
            "experimentalApi": true,
        }
    });

    if let Err(err) = rpc
        .request("initialize", Some(init_params), RPC_CONTROL_TIMEOUT)
        .await
    {
        child.cancel().await;
        return Err(err);
    }

    if let Err(err) = rpc.notify("initialized", Some(json!({}))).await {
        child.cancel().await;
        return Err(err);
    }

    let mut thread_params = Map::new();
    thread_params.insert(
        "cwd".to_owned(),
        Value::String(request.working_dir.to_string_lossy().into_owned()),
    );
    if let Some(model) = &request.model
        && !model.trim().is_empty()
    {
        thread_params.insert("model".to_owned(), Value::String(model.clone()));
    }
    thread_params.insert(
        "sandbox".to_owned(),
        Value::String(thread_config.sandbox.clone()),
    );
    thread_params.insert(
        "approvalPolicy".to_owned(),
        Value::String(thread_config.approval_policy.clone()),
    );
    let instructions = request.instructions_with_skills();
    if !instructions.is_empty() {
        thread_params.insert(
            "developerInstructions".to_owned(),
            Value::String(instructions),
        );
    }
    thread_params.insert("config".to_owned(), thread_config.config.clone());

    let (method, fallback_id) = match resume_thread_id {
        Some(existing_id) => {
            thread_params.insert("threadId".to_owned(), Value::String(existing_id.clone()));
            ("thread/resume", existing_id)
        }
        None => ("thread/start", format!("codex-{}", Ulid::generate())),
    };

    let thread_result = match rpc
        .request(
            method,
            Some(Value::Object(thread_params)),
            RPC_CONTROL_TIMEOUT,
        )
        .await
    {
        Ok(res) => res,
        Err(err) => {
            child.cancel().await;
            return Err(err);
        }
    };

    let thread_id = extract_thread_id(&thread_result).unwrap_or(fallback_id);

    let child_arc = Arc::new(AsyncMutex::new(child));
    let active_turn: Arc<AsyncMutex<Option<ActiveCodexTurn>>> = Arc::new(AsyncMutex::new(None));
    let pending_approvals: Arc<AsyncMutex<HashMap<String, IncomingRequest>>> =
        Arc::new(AsyncMutex::new(HashMap::new()));
    let alive = Arc::new(AtomicBool::new(true));
    let model = Arc::new(Mutex::new(request.model.clone()));

    let pump_task = tokio::spawn(run_codex_event_loop(
        channels,
        stderr_task,
        thread_id.clone(),
        model,
        Arc::clone(&active_turn),
        Arc::clone(&pending_approvals),
        Arc::clone(&alive),
    ));

    let state = CodexSessionState {
        request,
        thread_config,
        thread_id: thread_id.clone(),
        rpc,
        child: child_arc,
        active_turn,
        next_turn_seq: AtomicU64::new(0),
        pending_approvals,
        alive,
        pump_task,
    };

    let mut sessions = inner.sessions.lock().await;
    if let Some(prev) = sessions.remove(&thread_id) {
        prev.shutdown().await;
    }
    sessions.insert(thread_id.clone(), state);

    Ok(SessionHandle {
        id: thread_id,
        provider: "codex".to_owned(),
    })
}

async fn run_codex_event_loop(
    mut channels: JsonRpcChannels,
    stderr_task: JoinHandle<String>,
    thread_id: String,
    model_slot: Arc<Mutex<Option<String>>>,
    active_turn: Arc<AsyncMutex<Option<ActiveCodexTurn>>>,
    pending_approvals: Arc<AsyncMutex<HashMap<String, IncomingRequest>>>,
    alive: Arc<AtomicBool>,
) {
    let mut notif_open = true;
    let mut req_open = true;

    while notif_open || req_open {
        tokio::select! {
            maybe_notif = channels.notifications.recv(), if notif_open => {
                match maybe_notif {
                    Some(notif) => {
                        handle_codex_notification(notif, &thread_id, &model_slot, &active_turn).await;
                    }
                    None => {
                        notif_open = false;
                    }
                }
            }
            maybe_req = channels.requests.recv(), if req_open => {
                match maybe_req {
                    Some(req) => {
                        handle_codex_incoming_request(
                            req,
                            &thread_id,
                            &model_slot,
                            &active_turn,
                            &pending_approvals,
                        )
                        .await;
                    }
                    None => {
                        req_open = false;
                    }
                }
            }
        }
    }

    alive.store(false, Ordering::SeqCst);
    pending_approvals.lock().await.clear();

    let stderr_text = tokio::time::timeout(Duration::from_millis(250), stderr_task)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();

    if let Some(mut turn) = active_turn.lock().await.take() {
        let (error_class, message, reset_at) = if !stderr_text.trim().is_empty() {
            let trimmed = stderr_text.trim().to_owned();
            let (class, reset) = classify_provider_error(&trimmed, None, None);
            (class, trimmed, reset)
        } else {
            (
                ErrorClass::Agent,
                "codex app-server closed transport before completing the turn".to_owned(),
                None,
            )
        };
        let _ = turn
            .sender
            .send(AgentEvent::TurnFailed {
                error_class,
                message,
                reset_at,
                exit_code: None,
            })
            .await;
        turn.sender.finish().await;
        let _ = turn.done_tx.send(true);
    }
}

async fn handle_codex_incoming_request(
    req: IncomingRequest,
    thread_id: &str,
    model_slot: &Arc<Mutex<Option<String>>>,
    active_turn: &Arc<AsyncMutex<Option<ActiveCodexTurn>>>,
    pending_approvals: &Arc<AsyncMutex<HashMap<String, IncomingRequest>>>,
) {
    let params = req.params.clone().unwrap_or_else(|| json!({}));
    let is_approval = matches!(
        req.method.as_str(),
        "item/commandExecution/requestApproval"
            | "execCommandApproval"
            | "item/fileChange/requestApproval"
            | "applyPatchApproval"
    );

    if !is_approval {
        let err_msg = format!("unsupported client method '{}'", req.method);
        let _ = req.respond_err(-32601, err_msg, None).await;
        return;
    }

    let request_id = params
        .get("approvalId")
        .or_else(|| params.get("callId"))
        .or_else(|| params.get("itemId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("codex-approval-{}", Ulid::generate()));

    let (title, details) = match req.method.as_str() {
        "item/commandExecution/requestApproval" | "execCommandApproval" => {
            let command = params
                .get("command")
                .and_then(|c| {
                    c.as_str().map(str::to_owned).or_else(|| {
                        c.as_array().map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    })
                })
                .or_else(|| {
                    params
                        .get("reason")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            ("Approve command execution".to_owned(), command)
        }
        _ => {
            let reason = params
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    params
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            ("Approve file change".to_owned(), reason)
        }
    };

    pending_approvals
        .lock()
        .await
        .insert(request_id.clone(), req);

    let mut turn_guard = active_turn.lock().await;
    if let Some(turn) = turn_guard.as_mut() {
        ensure_codex_session_started(turn, thread_id, model_slot).await;
        let _ = turn
            .sender
            .send(AgentEvent::Request {
                request_id,
                kind: AgentRequestKind::Permission,
                title,
                details,
                payload: params,
            })
            .await;
    }
}

async fn handle_codex_notification(
    notif: IncomingNotification,
    thread_id: &str,
    model_slot: &Arc<Mutex<Option<String>>>,
    active_turn: &Arc<AsyncMutex<Option<ActiveCodexTurn>>>,
) {
    let params = notif.params.unwrap_or(Value::Null);
    let obj = params.as_object();

    let mut turn_guard = active_turn.lock().await;
    let Some(turn) = turn_guard.as_mut() else {
        return;
    };
    turn.sender.touch();

    match notif.method.as_str() {
        "turn/started" => {
            if let Some(tid) = extract_turn_id(&params) {
                turn.turn_id = Some(tid);
            }
            if let Some(model) = obj
                .and_then(|m| m.get("model").and_then(Value::as_str))
                .or_else(|| {
                    params
                        .get("turn")
                        .and_then(|t| t.get("model"))
                        .and_then(Value::as_str)
                })
            {
                set_opt(model_slot, model.to_owned());
            }
            ensure_codex_session_started(turn, thread_id, model_slot).await;
        }
        "item/agentMessage/delta" | "agentMessage/delta" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(delta) = obj
                .and_then(|m| m.get("delta").or_else(|| m.get("text")))
                .and_then(Value::as_str)
                && !delta.is_empty()
            {
                turn.accumulated_text.push_str(delta);
                turn.streamed_text = true;
                let _ = turn
                    .sender
                    .send(AgentEvent::MessageDelta {
                        text: delta.to_owned(),
                    })
                    .await;
            }
        }
        // Only the summary: `item/reasoning/textDelta` is the raw reasoning.
        "item/reasoning/summaryTextDelta" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                && !delta.is_empty()
            {
                turn.streamed_reasoning = true;
                let _ = turn
                    .sender
                    .send(AgentEvent::ReasoningDelta {
                        text: delta.to_owned(),
                    })
                    .await;
            }
        }
        "item/reasoning/summaryPartAdded" => {
            if turn.streamed_reasoning {
                let _ = turn
                    .sender
                    .send(AgentEvent::ReasoningDelta {
                        text: "\n\n".to_owned(),
                    })
                    .await;
            }
        }
        "item/commandExecution/outputDelta" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                && let Some(call_id) = params.get("itemId").and_then(Value::as_str)
                && !delta.is_empty()
            {
                let _ = turn
                    .sender
                    .send(AgentEvent::CommandOutputDelta {
                        call_id: call_id.to_owned(),
                        text: delta.to_owned(),
                    })
                    .await;
            }
        }
        "turn/plan/updated" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(entries) = parse_codex_plan(&params) {
                let _ = turn.sender.send(AgentEvent::PlanUpdated { entries }).await;
            }
        }
        "item/started" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(item) = obj.and_then(|m| m.get("item")).and_then(Value::as_object) {
                handle_codex_item_started(item, turn).await;
            }
        }
        "item/completed" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(item) = obj.and_then(|m| m.get("item")).and_then(Value::as_object) {
                handle_codex_item_completed(item, turn).await;
            }
        }
        "thread/tokenUsage/updated" | "tokenUsage/updated" | "turn/usage" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(usage_event) = parse_codex_usage(&params) {
                let _ = turn.sender.send(usage_event).await;
            }
        }
        "account/rateLimits/updated" => {
            if let Some(warning) = crate::usage_warning::codex_usage_warning(&params) {
                let _ = turn.sender.send(warning).await;
            }
        }
        "turn/completed" => {
            ensure_codex_session_started(turn, thread_id, model_slot).await;
            if let Some(mut finished_turn) = turn_guard.take() {
                handle_codex_turn_completed(&params, thread_id, &mut finished_turn).await;
                finished_turn.sender.finish().await;
                let _ = finished_turn.done_tx.send(true);
            }
        }
        "error" => {
            if let Some(mut finished_turn) = turn_guard.take() {
                let message = params
                    .get("message")
                    .or_else(|| params.get("error").and_then(|e| e.get("message")))
                    .and_then(Value::as_str)
                    .unwrap_or("codex reported an error")
                    .to_owned();
                let code = params
                    .get("code")
                    .or_else(|| params.get("error").and_then(|e| e.get("codexErrorInfo")))
                    .and_then(Value::as_str);
                let reset = params
                    .get("reset_at")
                    .or_else(|| params.get("resetAt"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (error_class, reset_at) = classify_provider_error(&message, code, reset);
                let _ = finished_turn
                    .sender
                    .send(AgentEvent::TurnFailed {
                        error_class,
                        message,
                        reset_at,
                        exit_code: None,
                    })
                    .await;
                finished_turn.sender.finish().await;
                let _ = finished_turn.done_tx.send(true);
            }
        }
        _ => {}
    }
}

async fn ensure_codex_session_started(
    turn: &mut ActiveCodexTurn,
    thread_id: &str,
    model_slot: &Arc<Mutex<Option<String>>>,
) {
    if !turn.session_started_emitted {
        turn.session_started_emitted = true;
        let _ = turn
            .sender
            .send(AgentEvent::SessionStarted {
                session_id: thread_id.to_owned(),
                provider: "codex".to_owned(),
                model: lock_opt(model_slot),
            })
            .await;
    }
}

async fn handle_codex_item_started(item: &Map<String, Value>, turn: &mut ActiveCodexTurn) {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
    let call_id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("codex-item")
        .to_owned();

    match item_type {
        "commandExecution" | "command_execution" => {
            let input = json!({
                "command": item.get("command").cloned().unwrap_or(Value::Null),
                "cwd": item.get("cwd").cloned().unwrap_or(Value::Null),
            });
            let _ = turn
                .sender
                .send(AgentEvent::ToolStarted {
                    call_id,
                    name: "command_execution".to_owned(),
                    input,
                })
                .await;
        }
        "fileChange" | "file_change" => {
            let input = item.get("changes").cloned().unwrap_or(Value::Null);
            let _ = turn
                .sender
                .send(AgentEvent::ToolStarted {
                    call_id,
                    name: "file_change".to_owned(),
                    input,
                })
                .await;
        }
        "mcpToolCall" | "toolCall" | "functionCall" => {
            let name = item
                .get("tool")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            let input = item
                .get("arguments")
                .or_else(|| item.get("input"))
                .cloned()
                .unwrap_or(Value::Null);
            let _ = turn
                .sender
                .send(AgentEvent::ToolStarted {
                    call_id,
                    name,
                    input,
                })
                .await;
        }
        _ => {}
    }
}

async fn handle_codex_item_completed(item: &Map<String, Value>, turn: &mut ActiveCodexTurn) {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
    let call_id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("codex-item")
        .to_owned();

    match item_type {
        "agentMessage" | "agent_message" => {
            if let Some(text) = extract_codex_message_text(item)
                && !text.is_empty()
            {
                let streamed = std::mem::take(&mut turn.streamed_text);
                if !streamed && turn.last_message.as_deref() == Some(text.as_str()) {
                    return;
                }
                if !streamed {
                    let _ = turn
                        .sender
                        .send(AgentEvent::MessageDelta { text: text.clone() })
                        .await;
                }
                turn.final_text = Some(text.clone());
                turn.last_message = Some(text.clone());
                // A structured answer is only a message once it is validated.
                if turn.expected_schema.is_none() {
                    let _ = turn
                        .sender
                        .send(AgentEvent::Message {
                            role: MessageRole::Assistant,
                            text,
                            structured_output: None,
                        })
                        .await;
                }
            }
        }
        "reasoning" => {
            let summary = codex_summary(item);
            let streamed = std::mem::take(&mut turn.streamed_reasoning);
            if !streamed && !summary.is_empty() {
                let _ = turn
                    .sender
                    .send(AgentEvent::ReasoningDelta {
                        text: summary.clone(),
                    })
                    .await;
            }
            // Without a summary in the item, the sender closes what it streamed.
            let _ = turn
                .sender
                .send(AgentEvent::Reasoning { text: summary })
                .await;
        }
        "commandExecution" | "command_execution" => {
            let exit_code = item.get("exitCode").and_then(Value::as_i64);
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            let is_error =
                status == "failed" || status == "declined" || exit_code.is_some_and(|c| c != 0);
            let output = json!({
                "stdout": item.get("aggregatedOutput").or_else(|| item.get("stdout")).cloned().unwrap_or(Value::Null),
                "exitCode": exit_code,
                "status": status,
            });
            let _ = turn
                .sender
                .send(AgentEvent::ToolFinished {
                    call_id,
                    name: "command_execution".to_owned(),
                    output,
                    is_error,
                })
                .await;
        }
        "fileChange" | "file_change" => {
            let status = item.get("status").and_then(Value::as_str).unwrap_or("");
            let is_error = status == "failed" || status == "declined";
            let changes = item.get("changes").cloned().unwrap_or(Value::Null);
            let _ = turn
                .sender
                .send(AgentEvent::ToolFinished {
                    call_id,
                    name: "file_change".to_owned(),
                    output: changes.clone(),
                    is_error,
                })
                .await;

            if !is_error && let Some(list) = changes.as_array() {
                for change in list {
                    if let Some(path) = change.get("path").and_then(Value::as_str) {
                        let kind = parse_codex_change_kind(change.get("kind"));
                        let _ = turn
                            .sender
                            .send(AgentEvent::FileChanged {
                                path: path.to_owned(),
                                kind,
                            })
                            .await;
                    }
                }
            }
        }
        "mcpToolCall" | "toolCall" | "functionCall" => {
            let name = item
                .get("tool")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            let output = item
                .get("result")
                .or_else(|| item.get("output"))
                .cloned()
                .unwrap_or(Value::Null);
            let is_error = item.get("error").is_some()
                || item.get("status").and_then(Value::as_str) == Some("failed");
            let _ = turn
                .sender
                .send(AgentEvent::ToolFinished {
                    call_id,
                    name,
                    output,
                    is_error,
                })
                .await;
        }
        _ => {}
    }
}

fn codex_summary(item: &Map<String, Value>) -> String {
    item.get("summary")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| {
                    part.as_str()
                        .or_else(|| part.get("text").and_then(Value::as_str))
                })
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default()
}

fn parse_codex_plan(params: &Value) -> Option<Vec<PlanEntry>> {
    let steps = params.get("plan")?.as_array()?;
    Some(
        steps
            .iter()
            .filter_map(|step| {
                let text = step.get("step").and_then(Value::as_str)?.to_owned();
                let status = match step.get("status").and_then(Value::as_str) {
                    Some("completed") => PlanStatus::Completed,
                    Some("inProgress" | "in_progress") => PlanStatus::InProgress,
                    _ => PlanStatus::Pending,
                };
                Some(PlanEntry { text, status })
            })
            .collect(),
    )
}

fn parse_codex_change_kind(kind_val: Option<&Value>) -> FileChangeKind {
    let raw = kind_val
        .and_then(|v| v.as_str().or_else(|| v.get("type").and_then(Value::as_str)))
        .unwrap_or("update")
        .to_ascii_lowercase();

    match raw.as_str() {
        "add" | "create" | "created" => FileChangeKind::Created,
        "delete" | "deleted" | "remove" => FileChangeKind::Deleted,
        "rename" | "renamed" => FileChangeKind::Renamed,
        _ => FileChangeKind::Modified,
    }
}

fn extract_codex_message_text(item: &Map<String, Value>) -> Option<String> {
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(content) = item.get("content").and_then(Value::as_array) {
        let mut out = String::new();
        for part in content {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn parse_codex_usage(params: &Value) -> Option<AgentEvent> {
    let candidate = params
        .get("tokenUsage")
        .and_then(|u| u.get("last").or_else(|| u.get("total")).or(Some(u)))
        .or_else(|| params.get("usage"))
        .unwrap_or(params);

    let input_tokens = candidate
        .get("inputTokens")
        .or_else(|| candidate.get("input_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = candidate
        .get("outputTokens")
        .or_else(|| candidate.get("output_tokens"))
        .and_then(Value::as_u64);
    let cache_read_tokens = candidate
        .get("cachedInputTokens")
        .or_else(|| candidate.get("cacheReadTokens"))
        .or_else(|| candidate.get("cache_read_tokens"))
        .and_then(Value::as_u64);

    if input_tokens.is_none() && output_tokens.is_none() && cache_read_tokens.is_none() {
        return None;
    }

    Some(AgentEvent::Usage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens: None,
        cost_usd: None,
    })
}

async fn handle_codex_turn_completed(params: &Value, thread_id: &str, turn: &mut ActiveCodexTurn) {
    let turn_obj = params.get("turn").unwrap_or(params);
    let status = turn_obj
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("completed");

    if status == "interrupted" {
        let _ = turn
            .sender
            .send(AgentEvent::TurnFailed {
                error_class: ErrorClass::Fatal,
                message: "turn interrupted".to_owned(),
                reset_at: None,
                exit_code: None,
            })
            .await;
        return;
    }

    if status == "failed" {
        let err_obj = turn_obj.get("error").unwrap_or(&Value::Null);
        let message = err_obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("codex turn failed")
            .to_owned();
        let code = err_obj.get("codexErrorInfo").and_then(Value::as_str);
        let reset = err_obj
            .get("reset_at")
            .or_else(|| err_obj.get("resetAt"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let (error_class, reset_at) = classify_provider_error(&message, code, reset);
        let _ = turn
            .sender
            .send(AgentEvent::TurnFailed {
                error_class,
                message,
                reset_at,
                exit_code: None,
            })
            .await;
        return;
    }

    let final_text = turn_obj
        .get("finalText")
        .or_else(|| turn_obj.get("final_text"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| turn.final_text.clone())
        .unwrap_or_else(|| turn.accumulated_text.clone());

    if let Some(schema) = &turn.expected_schema {
        match extract_strict_and_validate(&final_text, schema) {
            Ok(validated) => {
                let _ = turn
                    .sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: final_text.clone(),
                        structured_output: Some(validated.clone()),
                    })
                    .await;
                let _ = turn
                    .sender
                    .send(AgentEvent::TurnCompleted {
                        session_id: thread_id.to_owned(),
                        final_text,
                        structured_output: Some(validated),
                    })
                    .await;
            }
            Err(errs) => {
                let _ = turn
                    .sender
                    .send(AgentEvent::TurnFailed {
                        error_class: ErrorClass::Agent,
                        message: format!(
                            "structured output failed schema validation: {}",
                            errs.join("; ")
                        ),
                        reset_at: None,
                        exit_code: None,
                    })
                    .await;
            }
        }
        return;
    }

    if !final_text.is_empty() && turn.last_message.as_deref() != Some(final_text.as_str()) {
        let _ = turn
            .sender
            .send(AgentEvent::Message {
                role: MessageRole::Assistant,
                text: final_text.clone(),
                structured_output: None,
            })
            .await;
    }
    let _ = turn
        .sender
        .send(AgentEvent::TurnCompleted {
            session_id: thread_id.to_owned(),
            final_text,
            structured_output: None,
        })
        .await;
}

fn extract_thread_id(result: &Value) -> Option<String> {
    result
        .get("thread")
        .and_then(|t| t.get("id"))
        .or_else(|| result.get("threadId"))
        .or_else(|| result.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn extract_turn_id(result: &Value) -> Option<String> {
    result
        .get("turn")
        .and_then(|t| t.get("id"))
        .or_else(|| result.get("turnId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn lock_opt(slot: &Arc<Mutex<Option<String>>>) -> Option<String> {
    let guard = match slot.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.clone()
}

fn set_opt(slot: &Arc<Mutex<Option<String>>>, value: String) {
    let mut guard = match slot.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = Some(value);
}
