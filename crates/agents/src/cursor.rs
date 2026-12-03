//! Cursor CLI (`cursor-agent`) [`AgentProvider`] adapter.
//!
//! Runs one supervised `cursor-agent -p --output-format stream-json` process
//! per turn, preserves continuity via `--resume <session_id>`, isolates every
//! turn in a fresh temporary `CURSOR_CONFIG_DIR`, validates optional structured
//! outputs with at most one correction retry, and reports honest capabilities
//! (`steer = false`, `interactive_permissions = false`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kern_core::EnvPolicy;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use ulid::Ulid;

use crate::contract::{
    AgentProvider, AgentRequestResponse, AuthState, BoxFuture, PermissionMode,
    ProviderCapabilities, ProviderStatus, SessionHandle, SessionId, SessionRequest, TurnInput,
    TurnStream,
};
use crate::error::{AgentError, ErrorClass};
use crate::events::{AgentEvent, FileChangeKind, MessageRole, RedactedEventSender};
use crate::schema::extract_and_validate;
use crate::supervisor::{CancelHandle, ProcessSupervisor, SpawnSpec, StdioConfig};
use crate::transport::{DEFAULT_MAX_LINE_BYTES, StdioJsonlReader};

/// Default executable name for Cursor CLI.
pub const DEFAULT_CURSOR_BINARY: &str = "cursor-agent";

/// Environment variable pointing Cursor CLI to an isolated per-turn config directory.
pub const CURSOR_CONFIG_DIR_ENV: &str = "CURSOR_CONFIG_DIR";

const STATUS_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Concrete CLI arguments and `cli-config.json` document generated for a single Cursor turn.
#[derive(Debug, Clone)]
pub struct CursorTurnLaunchPlan {
    pub args: Vec<String>,
    pub cli_config: Value,
    pub env_policy: EnvPolicy,
}

struct CursorSessionState {
    request: SessionRequest,
    provider_session_id: Option<String>,
    active_cancel: Option<CancelHandle>,
}

struct CursorProviderInner {
    binary: PathBuf,
    supervisor: ProcessSupervisor,
    max_line_bytes: usize,
    sessions: Mutex<HashMap<SessionId, CursorSessionState>>,
}

/// [`AgentProvider`] implementation backed by `cursor-agent -p --output-format stream-json`.
#[derive(Clone)]
pub struct CursorProvider {
    inner: Arc<CursorProviderInner>,
}

impl Default for CursorProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CursorProvider {
    /// Creates a `CursorProvider` using `cursor-agent` from `PATH`.
    pub fn new() -> Self {
        Self::with_binary(DEFAULT_CURSOR_BINARY)
    }

    /// Creates a `CursorProvider` using a custom executable path (used by tests and `debug-agent --binary`).
    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(CursorProviderInner {
                binary: binary.into(),
                supervisor: ProcessSupervisor::new(),
                max_line_bytes: DEFAULT_MAX_LINE_BYTES,
                sessions: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Overrides the [`ProcessSupervisor`] used to spawn Cursor processes.
    pub fn with_supervisor(self, supervisor: ProcessSupervisor) -> Self {
        Self {
            inner: Arc::new(CursorProviderInner {
                binary: self.inner.binary.clone(),
                supervisor,
                max_line_bytes: self.inner.max_line_bytes,
                sessions: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Overrides the per-line byte limit on Cursor's stdout JSONL stream.
    pub fn with_max_line_bytes(self, max_line_bytes: usize) -> Self {
        Self {
            inner: Arc::new(CursorProviderInner {
                binary: self.inner.binary.clone(),
                supervisor: self.inner.supervisor.clone(),
                max_line_bytes: max_line_bytes.max(1),
                sessions: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn supervisor(&self) -> &ProcessSupervisor {
        &self.inner.supervisor
    }
}

/// Builds the CLI arguments, isolated `cli-config.json` document, and effective
/// [`EnvPolicy`] for a Cursor turn according to [`PermissionMode`].
pub fn build_cursor_turn_plan(
    request: &SessionRequest,
    resume_session_id: Option<&str>,
    prompt: &str,
) -> CursorTurnLaunchPlan {
    let mut args = vec![
        "-p".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
    ];

    match request.permission_mode {
        PermissionMode::ReadOnly => {
            args.push("--mode".to_owned());
            args.push("ask".to_owned());
        }
        PermissionMode::WorkspaceWrite => {
            args.push("--sandbox".to_owned());
            args.push("enabled".to_owned());
        }
    }

    if let Some(model) = &request.model
        && !model.trim().is_empty()
    {
        args.push("--model".to_owned());
        args.push(model.clone());
    }

    if let Some(sid) = resume_session_id
        && !sid.trim().is_empty()
    {
        args.push("--resume".to_owned());
        args.push(sid.to_owned());
    }

    args.push(prompt.to_owned());

    let cli_config = build_cursor_cli_config(request);

    let mut env_policy = request.env_policy.clone();
    env_policy.allow(CURSOR_CONFIG_DIR_ENV);

    CursorTurnLaunchPlan {
        args,
        cli_config,
        env_policy,
    }
}

fn build_cursor_cli_config(request: &SessionRequest) -> Value {
    let mut deny_rules = vec![
        // Deny network tools and commands.
        "WebFetch".to_owned(),
        "WebSearch".to_owned(),
        "Shell(curl *)".to_owned(),
        "Shell(wget *)".to_owned(),
        "Shell(ssh *)".to_owned(),
        "Shell(scp *)".to_owned(),
        "Shell(nc *)".to_owned(),
        "Shell(git push *)".to_owned(),
        "Shell(git fetch *)".to_owned(),
        "Shell(git pull *)".to_owned(),
        "Shell(git clone *)".to_owned(),
        // Deny MCP tool execution.
        "Mcp(*)".to_owned(),
        // Deny writes to .git metadata.
        "Write(.git/**)".to_owned(),
        "Write(**/.git/**)".to_owned(),
        "Edit(.git/**)".to_owned(),
        "Edit(**/.git/**)".to_owned(),
        // Deny reading or writing secret files.
        "Read(.env)".to_owned(),
        "Read(.env.*)".to_owned(),
        "Read(**/.env)".to_owned(),
        "Read(**/.env.*)".to_owned(),
        "Read(*.pem)".to_owned(),
        "Read(**/*.pem)".to_owned(),
        "Read(*.key)".to_owned(),
        "Read(**/*.key)".to_owned(),
        "Write(.env)".to_owned(),
        "Write(.env.*)".to_owned(),
        "Write(**/.env)".to_owned(),
        "Write(**/.env.*)".to_owned(),
        "Write(*.pem)".to_owned(),
        "Write(**/*.pem)".to_owned(),
        "Write(*.key)".to_owned(),
        "Write(**/*.key)".to_owned(),
    ];

    match request.permission_mode {
        PermissionMode::ReadOnly => {
            deny_rules.extend([
                "Write(**)".to_owned(),
                "Edit(**)".to_owned(),
                "Delete(**)".to_owned(),
                "Shell(*)".to_owned(),
            ]);
            json!({
                "version": 1,
                "mode": "ask",
                "sandbox": {
                    "enabled": true,
                    "network": false,
                    "writableRoots": []
                },
                "mcp": {
                    "enabled": false,
                    "servers": {}
                },
                "permissions": {
                    "allow": ["Read(**)"],
                    "deny": deny_rules
                }
            })
        }
        PermissionMode::WorkspaceWrite => {
            let roots: Vec<String> = if request.writable_roots.is_empty() {
                vec![request.working_dir.to_string_lossy().into_owned()]
            } else {
                request
                    .writable_roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect()
            };
            let mut allow_rules = vec!["Read(**)".to_owned()];
            for root in &roots {
                let clean = root.trim_end_matches('/');
                allow_rules.push(format!("Write({clean}/**)"));
                allow_rules.push(format!("Edit({clean}/**)"));
            }
            json!({
                "version": 1,
                "mode": "agent",
                "sandbox": {
                    "enabled": true,
                    "network": false,
                    "writableRoots": roots
                },
                "mcp": {
                    "enabled": false,
                    "servers": {}
                },
                "permissions": {
                    "allow": allow_rules,
                    "deny": deny_rules
                }
            })
        }
    }
}

impl AgentProvider for CursorProvider {
    fn id(&self) -> &str {
        "cursor"
    }

    fn status(&self) -> BoxFuture<'_, Result<ProviderStatus, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { check_cursor_status(&inner.binary, &inner.supervisor).await })
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            live_session: false,
            resume: true,
            structured_output: true,
            steer: false,
            interrupt: true,
            interactive_permissions: false,
            token_usage: false,
            cost: false,
        }
    }

    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let id = format!("cursor-{}", Ulid::generate());
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            sessions.insert(
                id.clone(),
                CursorSessionState {
                    request,
                    provider_session_id: None,
                    active_cancel: None,
                },
            );
            Ok(SessionHandle {
                id,
                provider: "cursor".to_owned(),
            })
        })
    }

    fn resume_session(
        &self,
        session_id: SessionId,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let mut sessions = match inner.sessions.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            sessions.insert(
                session_id.clone(),
                CursorSessionState {
                    request,
                    provider_session_id: Some(session_id.clone()),
                    active_cancel: None,
                },
            );
            Ok(SessionHandle {
                id: session_id,
                provider: "cursor".to_owned(),
            })
        })
    }

    fn start_turn(
        &self,
        session: &SessionHandle,
        input: TurnInput,
    ) -> BoxFuture<'_, Result<TurnStream, AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let (request, resume_id, turn_cancel) = {
                let mut sessions = match inner.sessions.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let state = sessions
                    .get_mut(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                let cancel = CancelHandle::new();
                state.active_cancel = Some(cancel.clone());
                (
                    state.request.clone(),
                    state.provider_session_id.clone(),
                    cancel,
                )
            };

            let (mut sender, stream) = RedactedEventSender::channel(request.redactor.clone(), 64);

            tokio::spawn(async move {
                run_cursor_turn(
                    inner,
                    session_id,
                    request,
                    resume_id,
                    input,
                    turn_cancel,
                    &mut sender,
                )
                .await;
                sender.finish().await;
            });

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
                provider: "cursor".to_owned(),
                capability: "steer",
            })
        })
    }

    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let cancel = {
                let sessions = match inner.sessions.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let state = sessions
                    .get(&session_id)
                    .ok_or(AgentError::SessionNotFound(session_id))?;
                state.active_cancel.clone()
            };
            if let Some(handle) = cancel {
                handle.cancel();
            }
            Ok(())
        })
    }

    fn respond_to_request(
        &self,
        _session: &SessionHandle,
        _response: AgentRequestResponse,
    ) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async {
            Err(AgentError::UnsupportedCapability {
                provider: "cursor".to_owned(),
                capability: "interactive_permissions",
            })
        })
    }

    fn close(&self, session: SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let removed = {
                let mut sessions = match inner.sessions.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                sessions.remove(&session.id)
            };
            match removed {
                Some(state) => {
                    if let Some(cancel) = state.active_cancel {
                        cancel.cancel();
                    }
                    Ok(())
                }
                None => Err(AgentError::SessionNotFound(session.id)),
            }
        })
    }
}

async fn check_cursor_status(
    binary: &Path,
    supervisor: &ProcessSupervisor,
) -> Result<ProviderStatus, AgentError> {
    let Some(resolved) = resolve_binary_path(binary) else {
        return Ok(ProviderStatus {
            installed: false,
            version: None,
            authenticated: AuthState::Unknown,
            binary_path: None,
            details: Some(format!("binary '{}' not found", binary.display())),
        });
    };

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/tmp"));
    let mut version_spec = SpawnSpec::new(resolved.to_string_lossy().into_owned(), &cwd);
    version_spec.args = vec!["--version".to_owned()];

    let version = match supervisor
        .run_to_output(version_spec, STATUS_CHECK_TIMEOUT)
        .await
    {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if text.is_empty() {
                let err_text = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                (!err_text.is_empty()).then_some(err_text)
            } else {
                Some(text)
            }
        }
        _ => None,
    };

    let mut status_spec = SpawnSpec::new(resolved.to_string_lossy().into_owned(), &cwd);
    status_spec.args = vec!["status".to_owned()];

    let (authenticated, details) = match supervisor
        .run_to_output(status_spec, STATUS_CHECK_TIMEOUT)
        .await
    {
        Ok(out) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let lower = combined.to_ascii_lowercase();
            let auth = if lower.contains("not logged in")
                || lower.contains("unauthenticated")
                || lower.contains("unauthorized")
                || lower.contains("login required")
                || lower.contains("sign in")
            {
                AuthState::Unauthenticated
            } else if out.status.success()
                && (lower.contains("logged in")
                    || lower.contains("authenticated")
                    || lower.contains("active session"))
            {
                AuthState::Authenticated
            } else {
                AuthState::Unknown
            };
            let trimmed = combined.trim().to_owned();
            (auth, (!trimmed.is_empty()).then_some(trimmed))
        }
        Err(err) => (AuthState::Unknown, Some(err.to_string())),
    };

    Ok(ProviderStatus {
        installed: true,
        version,
        authenticated,
        binary_path: Some(resolved),
        details,
    })
}

fn resolve_binary_path(binary: &Path) -> Option<PathBuf> {
    if binary.components().count() > 1 || binary.is_absolute() {
        return binary.is_file().then(|| binary.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

enum AttemptOutcome {
    Succeeded {
        session_id: Option<String>,
        final_text: String,
    },
    Failed {
        error_class: ErrorClass,
        message: String,
        reset_at: Option<String>,
        exit_code: Option<i32>,
    },
}

fn compose_initial_prompt(
    instructions: &str,
    prompt: &str,
    output_schema: Option<&Value>,
) -> String {
    let mut parts = Vec::new();
    if !instructions.trim().is_empty() {
        parts.push(instructions.trim().to_owned());
    }
    parts.push(prompt.to_owned());
    if let Some(schema) = output_schema {
        let schema_str =
            serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
        parts.push(format!(
            "Respond with valid JSON matching the following JSON Schema (no surrounding commentary):\n```json\n{schema_str}\n```"
        ));
    }
    parts.join("\n\n")
}

fn compose_correction_prompt(errors: &[String], schema: &Value) -> String {
    let schema_str = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    let bullet_errors = errors
        .iter()
        .map(|e| format!("- {e}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Your previous response did not match the required JSON Schema.\n\
Validation errors:\n{bullet_errors}\n\n\
Reply ONLY with valid JSON conforming strictly to this JSON Schema:\n```json\n{schema_str}\n```"
    )
}

async fn run_cursor_turn(
    inner: Arc<CursorProviderInner>,
    session_key: SessionId,
    request: SessionRequest,
    initial_resume_id: Option<String>,
    input: TurnInput,
    turn_cancel: CancelHandle,
    sender: &mut RedactedEventSender,
) {
    let effective_schema = input
        .output_schema
        .or_else(|| request.output_schema.clone());
    let effective_timeout = input.timeout.unwrap_or(request.timeout);

    let initial_prompt = compose_initial_prompt(
        &request.instructions,
        &input.prompt,
        effective_schema.as_ref(),
    );

    let first = run_cursor_process_attempt(
        &inner,
        &request,
        initial_resume_id.as_deref(),
        &initial_prompt,
        effective_timeout,
        effective_schema.is_some(),
        &turn_cancel,
        sender,
    )
    .await;

    let (mut cursor_sid, final_text) = match first {
        AttemptOutcome::Succeeded {
            session_id,
            final_text,
        } => {
            if let Some(ref sid) = session_id {
                store_provider_session_id(&inner, &session_key, sid.clone());
            }
            (session_id.or(initial_resume_id.clone()), final_text)
        }
        AttemptOutcome::Failed {
            error_class,
            message,
            reset_at,
            exit_code,
        } => {
            set_active_cancel(&inner, &session_key, None);
            let _ = sender
                .send(AgentEvent::TurnFailed {
                    error_class,
                    message,
                    reset_at,
                    exit_code,
                })
                .await;
            return;
        }
    };

    let Some(schema) = effective_schema else {
        set_active_cancel(&inner, &session_key, None);
        let resolved_sid = cursor_sid.unwrap_or_else(|| session_key.clone());
        let _ = sender
            .send(AgentEvent::TurnCompleted {
                session_id: resolved_sid,
                final_text,
                structured_output: None,
            })
            .await;
        return;
    };

    match extract_and_validate(&final_text, &schema) {
        Ok(validated) => {
            set_active_cancel(&inner, &session_key, None);
            let resolved_sid = cursor_sid.unwrap_or_else(|| session_key.clone());
            let _ = sender
                .send(AgentEvent::Message {
                    role: MessageRole::Assistant,
                    text: final_text.clone(),
                    structured_output: Some(validated.clone()),
                })
                .await;
            let _ = sender
                .send(AgentEvent::TurnCompleted {
                    session_id: resolved_sid,
                    final_text,
                    structured_output: Some(validated),
                })
                .await;
        }
        Err(first_errors) => {
            // Exactly one correction retry using --resume <session_id>.
            let correction_prompt = compose_correction_prompt(&first_errors, &schema);
            let retry = run_cursor_process_attempt(
                &inner,
                &request,
                cursor_sid.as_deref(),
                &correction_prompt,
                effective_timeout,
                true,
                &turn_cancel,
                sender,
            )
            .await;

            set_active_cancel(&inner, &session_key, None);

            match retry {
                AttemptOutcome::Failed {
                    error_class,
                    message,
                    reset_at,
                    exit_code,
                } => {
                    let _ = sender
                        .send(AgentEvent::TurnFailed {
                            error_class,
                            message,
                            reset_at,
                            exit_code,
                        })
                        .await;
                }
                AttemptOutcome::Succeeded {
                    session_id,
                    final_text: retry_text,
                } => {
                    if let Some(ref sid) = session_id {
                        store_provider_session_id(&inner, &session_key, sid.clone());
                        cursor_sid = Some(sid.clone());
                    }
                    match extract_and_validate(&retry_text, &schema) {
                        Ok(validated) => {
                            let resolved_sid = cursor_sid.unwrap_or_else(|| session_key.clone());
                            let _ = sender
                                .send(AgentEvent::Message {
                                    role: MessageRole::Assistant,
                                    text: retry_text.clone(),
                                    structured_output: Some(validated.clone()),
                                })
                                .await;
                            let _ = sender
                                .send(AgentEvent::TurnCompleted {
                                    session_id: resolved_sid,
                                    final_text: retry_text,
                                    structured_output: Some(validated),
                                })
                                .await;
                        }
                        Err(retry_errors) => {
                            let _ = sender
                                .send(AgentEvent::TurnFailed {
                                    error_class: ErrorClass::Agent,
                                    message: format!(
                                        "structured output failed schema validation after correction retry: {}",
                                        retry_errors.join("; ")
                                    ),
                                    reset_at: None,
                                    exit_code: None,
                                })
                                .await;
                        }
                    }
                }
            }
        }
    }
}

fn store_provider_session_id(
    inner: &CursorProviderInner,
    session_key: &str,
    provider_session_id: String,
) {
    let mut sessions = match inner.sessions.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(state) = sessions.get_mut(session_key) {
        state.provider_session_id = Some(provider_session_id);
    }
}

fn set_active_cancel(inner: &CursorProviderInner, session_key: &str, cancel: Option<CancelHandle>) {
    let mut sessions = match inner.sessions.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(state) = sessions.get_mut(session_key) {
        state.active_cancel = cancel;
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_cursor_process_attempt(
    inner: &CursorProviderInner,
    request: &SessionRequest,
    resume_session_id: Option<&str>,
    prompt: &str,
    timeout: Duration,
    defer_message_emit: bool,
    turn_cancel: &CancelHandle,
    sender: &mut RedactedEventSender,
) -> AttemptOutcome {
    if turn_cancel.is_cancelled() {
        return AttemptOutcome::Failed {
            error_class: ErrorClass::Fatal,
            message: "turn interrupted".to_owned(),
            reset_at: None,
            exit_code: None,
        };
    }

    // Dedicated per-turn CURSOR_CONFIG_DIR cleaned up automatically when `config_dir` drops.
    let config_dir = match create_temp_config_dir().await {
        Ok(dir) => dir,
        Err(err) => {
            return AttemptOutcome::Failed {
                error_class: ErrorClass::Environment,
                message: format!("failed to create CURSOR_CONFIG_DIR: {err}"),
                reset_at: None,
                exit_code: None,
            };
        }
    };

    let plan = build_cursor_turn_plan(request, resume_session_id, prompt);
    let config_path = config_dir.path().join("cli-config.json");
    let config_bytes = match serde_json::to_vec_pretty(&plan.cli_config) {
        Ok(bytes) => bytes,
        Err(err) => {
            return AttemptOutcome::Failed {
                error_class: ErrorClass::Environment,
                message: format!("failed to serialize cli-config.json: {err}"),
                reset_at: None,
                exit_code: None,
            };
        }
    };
    if let Err(err) = tokio::fs::write(&config_path, config_bytes).await {
        return AttemptOutcome::Failed {
            error_class: ErrorClass::Environment,
            message: format!("failed to write cli-config.json: {err}"),
            reset_at: None,
            exit_code: None,
        };
    }

    if turn_cancel.is_cancelled() {
        drop(config_dir);
        return AttemptOutcome::Failed {
            error_class: ErrorClass::Fatal,
            message: "turn interrupted".to_owned(),
            reset_at: None,
            exit_code: None,
        };
    }

    let mut env_overrides: BTreeMap<String, String> = request.env_overrides.clone();
    env_overrides.insert(
        CURSOR_CONFIG_DIR_ENV.to_owned(),
        config_dir.path().to_string_lossy().into_owned(),
    );

    let mut spec = SpawnSpec::new(
        inner.binary.to_string_lossy().into_owned(),
        &request.working_dir,
    );
    spec.args = plan.args;
    spec.env_policy = plan.env_policy;
    spec.env_overrides = env_overrides;
    spec.stdin = StdioConfig::Null;
    spec.stdout = StdioConfig::Piped;
    spec.stderr = StdioConfig::Piped;

    let mut child = match inner.supervisor.spawn(spec) {
        Ok(c) => c,
        Err(err) => {
            drop(config_dir);
            return AttemptOutcome::Failed {
                error_class: ErrorClass::Environment,
                message: err.to_string(),
                reset_at: None,
                exit_code: None,
            };
        }
    };

    let stdout = match child.take_stdout() {
        Some(s) => s,
        None => {
            child.cancel().await;
            drop(config_dir);
            return AttemptOutcome::Failed {
                error_class: ErrorClass::Environment,
                message: "cursor child stdout was not piped".to_owned(),
                reset_at: None,
                exit_code: None,
            };
        }
    };
    let stderr_pipe = child.take_stderr();
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(err) = stderr_pipe {
            let _ = err.take(256 * 1024).read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let mut reader = StdioJsonlReader::new(stdout, inner.max_line_bytes);
    let mut state = StreamParseState {
        session_id: resume_session_id.map(str::to_owned),
        model: request.model.clone(),
        session_started_emitted: false,
        accumulated_text: String::new(),
        final_text: None,
        emitted_final_message: false,
        failure: None,
        defer_message_emit,
    };

    let deadline = tokio::time::Instant::now() + timeout;
    let mut read_error: Option<AgentError> = None;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            read_error = Some(AgentError::Timeout(timeout));
            break;
        }

        tokio::select! {
            biased;
            () = turn_cancel.cancelled() => {
                read_error = Some(AgentError::Cancelled);
                break;
            }
            line_res = tokio::time::timeout(remaining, reader.read_line_bounded()) => {
                match line_res {
                    Ok(Ok(Some(line))) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(value) => {
                                process_cursor_json_line(&value, &mut state, sender).await;
                            }
                            Err(err) => {
                                tracing::debug!(error = %err, "ignoring non-JSON stdout line from cursor");
                            }
                        }
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(err)) => {
                        read_error = Some(err);
                        break;
                    }
                    Err(_) => {
                        read_error = Some(AgentError::Timeout(timeout));
                        break;
                    }
                }
            }
        }
    }

    let exit_result = if let Some(err) = read_error {
        child.cancel().await;
        let _ = tokio::time::timeout(Duration::from_millis(500), stderr_task).await;
        drop(config_dir);
        return match err {
            AgentError::Cancelled => AttemptOutcome::Failed {
                error_class: ErrorClass::Fatal,
                message: "turn interrupted".to_owned(),
                reset_at: None,
                exit_code: None,
            },
            AgentError::Timeout(dur) => AttemptOutcome::Failed {
                error_class: ErrorClass::Transient,
                message: format!("cursor process timed out after {dur:?}"),
                reset_at: None,
                exit_code: None,
            },
            other => AttemptOutcome::Failed {
                error_class: other.error_class(),
                message: other.to_string(),
                reset_at: None,
                exit_code: None,
            },
        };
    } else {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::select! {
            biased;
            () = turn_cancel.cancelled() => {
                child.cancel().await;
                Err(AgentError::Cancelled)
            }
            res = child.wait_with_timeout(remaining.max(Duration::from_millis(50))) => res,
        }
    };

    let stderr_text = tokio::time::timeout(Duration::from_millis(500), stderr_task)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    drop(config_dir);

    match exit_result {
        Err(AgentError::Cancelled) => AttemptOutcome::Failed {
            error_class: ErrorClass::Fatal,
            message: "turn interrupted".to_owned(),
            reset_at: None,
            exit_code: None,
        },
        Err(AgentError::Timeout(dur)) => AttemptOutcome::Failed {
            error_class: ErrorClass::Transient,
            message: format!("cursor process timed out after {dur:?}"),
            reset_at: None,
            exit_code: None,
        },
        Err(err) => AttemptOutcome::Failed {
            error_class: err.error_class(),
            message: err.to_string(),
            reset_at: None,
            exit_code: None,
        },
        Ok(status) => {
            if let Some(fail) = state.failure {
                return AttemptOutcome::Failed {
                    error_class: fail.error_class,
                    message: fail.message,
                    reset_at: fail.reset_at,
                    exit_code: status.code(),
                };
            }

            if !status.success() {
                let raw_msg = if !stderr_text.trim().is_empty() {
                    stderr_text.trim().to_owned()
                } else if !state.accumulated_text.trim().is_empty() {
                    state.accumulated_text.trim().to_owned()
                } else {
                    format!("cursor-agent exited with status {:?}", status.code())
                };
                let (error_class, reset_at) = classify_cursor_error(&raw_msg, None, None);
                return AttemptOutcome::Failed {
                    error_class,
                    message: raw_msg,
                    reset_at,
                    exit_code: status.code(),
                };
            }

            let final_text = state
                .final_text
                .unwrap_or_else(|| state.accumulated_text.clone());

            if !state.defer_message_emit && !state.emitted_final_message && !final_text.is_empty() {
                let _ = sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: final_text.clone(),
                        structured_output: None,
                    })
                    .await;
            }

            AttemptOutcome::Succeeded {
                session_id: state.session_id,
                final_text,
            }
        }
    }
}

async fn create_temp_config_dir() -> Result<TempDir, std::io::Error> {
    tokio::task::spawn_blocking(|| {
        tempfile::Builder::new()
            .prefix("kern-cursor-config-")
            .tempdir()
    })
    .await
    .map_err(|err| std::io::Error::other(err.to_string()))?
}

struct ParsedFailure {
    error_class: ErrorClass,
    message: String,
    reset_at: Option<String>,
}

struct StreamParseState {
    session_id: Option<String>,
    model: Option<String>,
    session_started_emitted: bool,
    accumulated_text: String,
    final_text: Option<String>,
    emitted_final_message: bool,
    failure: Option<ParsedFailure>,
    defer_message_emit: bool,
}

async fn process_cursor_json_line(
    value: &Value,
    state: &mut StreamParseState,
    sender: &mut RedactedEventSender,
) {
    let Some(obj) = value.as_object() else {
        return;
    };

    // Opportunistically capture session_id whenever Cursor includes it.
    if let Some(sid) = extract_str(obj, &["session_id", "sessionId"]) {
        state.session_id = Some(sid.to_owned());
    }
    if let Some(model) = extract_str(obj, &["model"]) {
        state.model = Some(model.to_owned());
    }

    let event_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let subtype = obj.get("subtype").and_then(Value::as_str).unwrap_or("");

    match event_type {
        "system" => {
            if !state.session_started_emitted && (subtype == "init" || state.session_id.is_some()) {
                state.session_started_emitted = true;
                let sid = state
                    .session_id
                    .clone()
                    .unwrap_or_else(|| format!("cursor-{}", Ulid::generate()));
                let _ = sender
                    .send(AgentEvent::SessionStarted {
                        session_id: sid,
                        provider: "cursor".to_owned(),
                        model: state.model.clone(),
                    })
                    .await;
            }
        }
        "assistant" => {
            ensure_session_started(state, sender).await;
            let text = extract_assistant_text(obj);
            let is_delta =
                obj.get("delta").and_then(Value::as_bool).unwrap_or(false) || subtype == "delta";
            if let Some(text) = text
                && !text.is_empty()
            {
                if is_delta {
                    state.accumulated_text.push_str(&text);
                    let _ = sender.send(AgentEvent::MessageDelta { text }).await;
                } else {
                    // Non-delta assistant message: emit as delta if nothing was streamed yet.
                    if state.accumulated_text.is_empty() {
                        let _ = sender
                            .send(AgentEvent::MessageDelta { text: text.clone() })
                            .await;
                    }
                    state.accumulated_text = text.clone();
                    state.final_text = Some(text.clone());
                    if !state.defer_message_emit {
                        state.emitted_final_message = true;
                        let _ = sender
                            .send(AgentEvent::Message {
                                role: MessageRole::Assistant,
                                text,
                                structured_output: None,
                            })
                            .await;
                    }
                }
            }
        }
        "content_block_delta" => {
            ensure_session_started(state, sender).await;
            if let Some(text) = obj
                .get("delta")
                .and_then(|d| d.get("text"))
                .and_then(Value::as_str)
                && !text.is_empty()
            {
                state.accumulated_text.push_str(text);
                let _ = sender
                    .send(AgentEvent::MessageDelta {
                        text: text.to_owned(),
                    })
                    .await;
            }
        }
        "tool_call" => {
            ensure_session_started(state, sender).await;
            handle_cursor_tool_call(obj, subtype, sender).await;
        }
        "file_changed" => {
            ensure_session_started(state, sender).await;
            if let Some(path) = extract_str(obj, &["path", "file_path"]) {
                let kind = match obj
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("modified")
                {
                    "created" => FileChangeKind::Created,
                    "deleted" => FileChangeKind::Deleted,
                    "renamed" => FileChangeKind::Renamed,
                    _ => FileChangeKind::Modified,
                };
                let _ = sender
                    .send(AgentEvent::FileChanged {
                        path: path.to_owned(),
                        kind,
                    })
                    .await;
            }
        }
        "usage" => {
            if let Some(usage_event) = parse_usage_event(obj) {
                let _ = sender.send(usage_event).await;
            }
        }
        "result" => {
            ensure_session_started(state, sender).await;
            if let Some(usage_obj) = obj.get("usage").and_then(Value::as_object)
                && let Some(usage_event) = parse_usage_event(usage_obj)
            {
                let _ = sender.send(usage_event).await;
            }

            let is_error = obj
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || subtype == "error";
            if is_error {
                let message = extract_error_message(obj);
                let code = extract_str(obj, &["code", "error_code"]);
                let explicit_reset = extract_reset_field(obj);
                let (error_class, reset_at) = classify_cursor_error(&message, code, explicit_reset);
                state.failure = Some(ParsedFailure {
                    error_class,
                    message,
                    reset_at,
                });
            } else if let Some(result_text) = obj.get("result").and_then(Value::as_str)
                && !result_text.is_empty()
            {
                state.final_text = Some(result_text.to_owned());
            }
        }
        "error" => {
            let message = extract_error_message(obj);
            let code = extract_str(obj, &["code", "error_code"]);
            let explicit_reset = extract_reset_field(obj);
            let (error_class, reset_at) = classify_cursor_error(&message, code, explicit_reset);
            state.failure = Some(ParsedFailure {
                error_class,
                message,
                reset_at,
            });
        }
        _ => {}
    }
}

async fn ensure_session_started(state: &mut StreamParseState, sender: &mut RedactedEventSender) {
    if !state.session_started_emitted {
        state.session_started_emitted = true;
        let sid = state
            .session_id
            .clone()
            .unwrap_or_else(|| format!("cursor-{}", Ulid::generate()));
        let _ = sender
            .send(AgentEvent::SessionStarted {
                session_id: sid,
                provider: "cursor".to_owned(),
                model: state.model.clone(),
            })
            .await;
    }
}

fn extract_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            return Some(val);
        }
    }
    None
}

fn extract_assistant_text(obj: &Map<String, Value>) -> Option<String> {
    if let Some(text) = obj.get("text").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(msg) = obj.get("message").and_then(Value::as_object) {
        if let Some(text) = msg.get("text").and_then(Value::as_str) {
            return Some(text.to_owned());
        }
        if let Some(content) = msg.get("content").and_then(Value::as_array) {
            let mut joined = String::new();
            for block in content {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    joined.push_str(text);
                }
            }
            if !joined.is_empty() {
                return Some(joined);
            }
        }
    }
    None
}

async fn handle_cursor_tool_call(
    obj: &Map<String, Value>,
    subtype: &str,
    sender: &mut RedactedEventSender,
) {
    let call_id = extract_str(obj, &["call_id", "callId", "id"])
        .unwrap_or("tool-call")
        .to_owned();

    // Cursor emits either flat `{name, input/output}` or nested `{tool_call: {<toolName>: {args, result}}}`.
    let (name, input, output, is_error, file_change) = if let Some(tc_obj) =
        obj.get("tool_call").and_then(Value::as_object)
        && let Some((tool_key, tool_body)) = tc_obj.iter().next()
    {
        let args = tool_body.get("args").cloned().unwrap_or(Value::Null);
        let result = tool_body.get("result").cloned().unwrap_or(Value::Null);
        let is_err = result.get("error").is_some()
            || obj
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let change = infer_file_change_from_tool(tool_key, &args, is_err);
        (tool_key.clone(), args, result, is_err, change)
    } else {
        let name = extract_str(obj, &["name", "tool_name"])
            .unwrap_or("unknown_tool")
            .to_owned();
        let input = obj
            .get("input")
            .or_else(|| obj.get("args"))
            .cloned()
            .unwrap_or(Value::Null);
        let output = obj
            .get("output")
            .or_else(|| obj.get("result"))
            .cloned()
            .unwrap_or(Value::Null);
        let is_err = obj
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let change = infer_file_change_from_tool(&name, &input, is_err);
        (name, input, output, is_err, change)
    };

    match subtype {
        "started" | "start" => {
            let _ = sender
                .send(AgentEvent::ToolStarted {
                    call_id,
                    name,
                    input,
                })
                .await;
        }
        "completed" | "finished" | "end" => {
            let _ = sender
                .send(AgentEvent::ToolFinished {
                    call_id,
                    name,
                    output,
                    is_error,
                })
                .await;
            if let Some((path, kind)) = file_change {
                let _ = sender.send(AgentEvent::FileChanged { path, kind }).await;
            }
        }
        _ => {}
    }
}

fn infer_file_change_from_tool(
    tool_name: &str,
    args: &Value,
    is_error: bool,
) -> Option<(String, FileChangeKind)> {
    if is_error {
        return None;
    }
    let lower = tool_name.to_ascii_lowercase();
    let kind = if lower.contains("delete") || lower.contains("remove") {
        FileChangeKind::Deleted
    } else if lower.contains("create") {
        FileChangeKind::Created
    } else if lower.contains("write") || lower.contains("edit") || lower.contains("patch") {
        FileChangeKind::Modified
    } else {
        return None;
    };

    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .or_else(|| args.get("target_file"))
        .and_then(Value::as_str)?;
    Some((path.to_owned(), kind))
}

fn parse_usage_event(obj: &Map<String, Value>) -> Option<AgentEvent> {
    let input_tokens = obj.get("input_tokens").and_then(Value::as_u64);
    let output_tokens = obj.get("output_tokens").and_then(Value::as_u64);
    let cache_read_tokens = obj.get("cache_read_tokens").and_then(Value::as_u64);
    let cache_write_tokens = obj.get("cache_write_tokens").and_then(Value::as_u64);
    let cost_usd = obj
        .get("cost_usd")
        .or_else(|| obj.get("total_cost_usd"))
        .and_then(Value::as_f64);

    if input_tokens.is_none()
        && output_tokens.is_none()
        && cache_read_tokens.is_none()
        && cache_write_tokens.is_none()
        && cost_usd.is_none()
    {
        return None;
    }

    Some(AgentEvent::Usage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost_usd,
    })
}

fn extract_error_message(obj: &Map<String, Value>) -> String {
    if let Some(msg) = extract_str(obj, &["message", "error", "result"]) {
        return msg.to_owned();
    }
    if let Some(err_obj) = obj.get("error").and_then(Value::as_object)
        && let Some(msg) = extract_str(err_obj, &["message", "detail"])
    {
        return msg.to_owned();
    }
    "cursor-agent reported an error".to_owned()
}

fn extract_reset_field(obj: &Map<String, Value>) -> Option<String> {
    if let Some(reset) = extract_str(obj, &["reset_at", "resetAt", "resets_at", "resetsAt"]) {
        return Some(reset.to_owned());
    }
    if let Some(err_obj) = obj.get("error").and_then(Value::as_object)
        && let Some(reset) = extract_str(err_obj, &["reset_at", "resetAt", "resets_at", "resetsAt"])
    {
        return Some(reset.to_owned());
    }
    None
}

/// Classifies Cursor CLI error text/codes into a normalized [`ErrorClass`]
/// and extracts an ISO-8601/RFC3339 reset timestamp when present.
pub fn classify_cursor_error(
    message: &str,
    code: Option<&str>,
    explicit_reset_at: Option<String>,
) -> (ErrorClass, Option<String>) {
    let combined = match code {
        Some(c) => format!("{c} {message}").to_ascii_lowercase(),
        None => message.to_ascii_lowercase(),
    };

    if combined.contains("rate_limit")
        || combined.contains("rate limit")
        || combined.contains("too many requests")
        || combined.contains("429")
        || combined.contains("quota exceeded")
        || combined.contains("usage limit")
        || combined.contains("limit reached")
    {
        let reset = explicit_reset_at.or_else(|| extract_iso_timestamp(message));
        return (ErrorClass::RateLimit, reset);
    }

    if combined.contains("unauthenticated")
        || combined.contains("unauthorized")
        || combined.contains("not logged in")
        || combined.contains("authentication")
        || combined.contains("auth_error")
        || combined.contains("invalid api key")
        || combined.contains("login required")
        || combined.contains("expired token")
        || combined.contains("401")
    {
        return (ErrorClass::Auth, None);
    }

    if combined.contains("timed out")
        || combined.contains("timeout")
        || combined.contains("temporarily unavailable")
        || combined.contains("overloaded")
        || combined.contains("connection reset")
        || combined.contains("502")
        || combined.contains("503")
    {
        return (ErrorClass::Transient, None);
    }

    if combined.contains("command not found")
        || combined.contains("no such file")
        || combined.contains("permission denied")
    {
        return (ErrorClass::Environment, None);
    }

    (ErrorClass::Agent, explicit_reset_at)
}

/// Finds an ISO-8601 / RFC3339 timestamp like `2026-12-03T05:00:00Z` inside an error message.
fn extract_iso_timestamp(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    for i in 0..=bytes.len() - 20 {
        // Check `YYYY-MM-DDTHH:MM:SS` shape.
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
            && (bytes[i + 10] == b'T' || bytes[i + 10] == b't')
            && bytes[i + 11..i + 13].iter().all(u8::is_ascii_digit)
            && bytes[i + 13] == b':'
            && bytes[i + 14..i + 16].iter().all(u8::is_ascii_digit)
            && bytes[i + 16] == b':'
            && bytes[i + 17..i + 19].iter().all(u8::is_ascii_digit)
        {
            let mut end = i + 19;
            // Optional fractional seconds `.123`
            if end < bytes.len() && bytes[end] == b'.' {
                end += 1;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
            }
            // Required timezone `Z` or `±HH:MM`
            if end < bytes.len() && (bytes[end] == b'Z' || bytes[end] == b'z') {
                end += 1;
                return Some(text[i..end].to_owned());
            }
            if end + 6 <= bytes.len()
                && (bytes[end] == b'+' || bytes[end] == b'-')
                && bytes[end + 1..end + 3].iter().all(u8::is_ascii_digit)
                && bytes[end + 3] == b':'
                && bytes[end + 4..end + 6].iter().all(u8::is_ascii_digit)
            {
                end += 6;
                return Some(text[i..end].to_owned());
            }
        }
    }
    None
}
