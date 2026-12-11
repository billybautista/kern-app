//! Claude Code (`claude`) live-session [`AgentProvider`] adapter.
//!
//! Runs a persistent `claude -p --input-format stream-json --output-format stream-json --verbose`
//! process across turns, supports stdio control requests/responses for interactive
//! permissions and in-turn interrupts, in-flight steering via stdin, role-based
//! settings/tool/`--add-dir` isolation, `--resume`, `--json-schema` structured
//! output validation, token/USD usage reporting, and mandatory redaction via
//! [`RedactedEventSender`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use tokio::process::ChildStdin;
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
use crate::model_discovery::{ModelCatalog, discover_claude_models, fallback_model};
use crate::provider_status_check::{classify_provider_error, run_passive_status};
use crate::schema::{extract_and_validate, validate_json_schema};
use crate::supervisor::{ProcessSupervisor, SpawnSpec, StdioConfig, SupervisedChild};
use crate::transport::{DEFAULT_MAX_LINE_BYTES, StdioJsonlReader, StdioJsonlWriter};

/// Default executable name for Claude Code CLI.
pub const DEFAULT_CLAUDE_BINARY: &str = "claude";

/// Prefix of the session handles Kern makes; the CLI ids are UUIDs.
const KERN_HANDLE_PREFIX: &str = "claude-";

/// A handle Kern made (`claude-` and a ULID), not an id the CLI gave.
fn is_kern_handle(id: &str) -> bool {
    id.strip_prefix(KERN_HANDLE_PREFIX)
        .is_some_and(|rest| rest.len() == 26 && rest.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// `Bash` only runs the git and `gh` commands that read: see
/// [`crate::git_access::READ_COMMANDS`].
const CLAUDE_READ_ONLY_TOOLS: &str = "Read,Glob,Grep,Bash";
const CLAUDE_READ_ONLY_DISALLOWED_TOOLS: &str =
    "Write,Edit,MultiEdit,NotebookEdit,WebFetch,WebSearch";
const CLAUDE_WRITE_DISALLOWED_TOOLS: &str = "WebFetch,WebSearch";

/// Concrete CLI arguments and temporary config files generated for a Claude Code session.
#[derive(Debug, Clone)]
pub struct ClaudeLaunchPlan {
    pub args: Vec<String>,
    pub settings: Value,
    pub mcp_config: Value,
    /// Files of the plugin that carries the skills of the session, by path.
    pub skill_files: Vec<(PathBuf, String)>,
}

/// The skills go in a plugin of their own next to the settings, so nothing is
/// written in the repository or in the user's Claude folder.
fn skill_plugin(dir: &Path, skills: &[crate::contract::AgentSkill]) -> Vec<(PathBuf, String)> {
    let manifest = json!({
        "name": "kern",
        "description": "Skills of a Kern session",
        "version": "1.0.0"
    });
    let mut files = vec![(
        dir.join(".claude-plugin").join("plugin.json"),
        manifest.to_string(),
    )];
    for skill in skills {
        // A JSON string is valid YAML, so any description is safe here.
        let name = serde_json::to_string(&skill.name).unwrap_or_default();
        let description = serde_json::to_string(skill.description.trim()).unwrap_or_default();
        files.push((
            dir.join("skills").join(&skill.name).join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: {description}\n---\n\n{}\n",
                skill.body.trim()
            ),
        ));
    }
    files
}

/// Builds the CLI arguments, isolated `settings.json` document, and empty
/// `mcp.json` configuration for a Claude Code session according to [`PermissionMode`].
pub fn build_claude_launch_plan(
    request: &SessionRequest,
    settings_path: &Path,
    mcp_config_path: &Path,
    resume_session_id: Option<&str>,
    output_schema: Option<&Value>,
) -> ClaudeLaunchPlan {
    let mut args = vec![
        "-p".to_owned(),
        "--input-format".to_owned(),
        "stream-json".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--include-partial-messages".to_owned(),
        "--permission-prompt-tool".to_owned(),
        "stdio".to_owned(),
        "--setting-sources".to_owned(),
        String::new(),
        "--settings".to_owned(),
        settings_path.to_string_lossy().into_owned(),
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        mcp_config_path.to_string_lossy().into_owned(),
    ];

    if let Some(model) = &request.model
        && !model.trim().is_empty()
    {
        args.push("--model".to_owned());
        args.push(model.clone());
    }

    if let Some(effort) = &request.effort {
        args.push("--effort".to_owned());
        args.push(effort.clone());
    }

    if !request.instructions.trim().is_empty() {
        args.push("--append-system-prompt".to_owned());
        args.push(request.instructions.trim().to_owned());
    }

    if let Some(sid) = resume_session_id
        && !sid.trim().is_empty()
    {
        args.push("--resume".to_owned());
        args.push(sid.to_owned());
    }

    if let Some(schema) = output_schema {
        let encoded = serde_json::to_string(schema).unwrap_or_else(|_| "{}".to_owned());
        args.push("--json-schema".to_owned());
        args.push(encoded);
    }

    let mut skill_files = Vec::new();
    if !request.skills.is_empty() {
        let dir = settings_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("kern-skills");
        skill_files = skill_plugin(&dir, &request.skills);
        args.push("--plugin-dir".to_owned());
        args.push(dir.to_string_lossy().into_owned());
    }

    match request.permission_mode {
        PermissionMode::ReadOnly => {
            args.push("--tools".to_owned());
            if request.skills.is_empty() {
                args.push(CLAUDE_READ_ONLY_TOOLS.to_owned());
            } else {
                args.push(format!("{CLAUDE_READ_ONLY_TOOLS},Skill"));
            }
            args.push("--disallowedTools".to_owned());
            args.push(CLAUDE_READ_ONLY_DISALLOWED_TOOLS.to_owned());
            // Whatever the allow rules do not cover is refused without asking:
            // a read-only role works on its own and never waits on the user.
            args.push("--permission-mode".to_owned());
            args.push("dontAsk".to_owned());
        }
        PermissionMode::WorkspaceWrite => {
            args.push("--disallowedTools".to_owned());
            args.push(CLAUDE_WRITE_DISALLOWED_TOOLS.to_owned());
            if lets_writer_work_unasked(request) {
                // Edits inside the folders below need no question.
                args.push("--permission-mode".to_owned());
                args.push("acceptEdits".to_owned());
            }
            let roots: Vec<&PathBuf> = if request.writable_roots.is_empty() {
                vec![&request.working_dir]
            } else {
                request.writable_roots.iter().collect()
            };
            for root in roots {
                args.push("--add-dir".to_owned());
                args.push(root.to_string_lossy().into_owned());
            }
        }
    }

    for root in &request.readable_roots {
        args.push("--add-dir".to_owned());
        args.push(root.to_string_lossy().into_owned());
    }

    let settings = build_claude_settings(request);
    let mcp_config = json!({ "mcpServers": {} });

    ClaudeLaunchPlan {
        args,
        settings,
        mcp_config,
        skill_files,
    }
}

/// A role that may write works like Codex does: it does not ask before editing
/// files or running commands in its folder. That covers the chat of a session
/// and the writing roles of a task (the Developer and the review fixer), which
/// only get write access inside their own worktree. The deny rules and the
/// filesystem sandbox still hold. The debug agent keeps asking.
///
/// Auto-approving every shell command is only safe while the operating system
/// confines what the process can write, so without a sandbox profile nothing is
/// approved unasked: Claude's own edit rules only cover its tools, not `Bash`.
fn lets_writer_work_unasked(request: &SessionRequest) -> bool {
    request.permission_mode == PermissionMode::WorkspaceWrite
        && request.role != "debug-agent"
        && request.sandbox_profile.is_some()
}

fn build_claude_settings(request: &SessionRequest) -> Value {
    let mut deny_rules = vec![
        // Network tools and commands.
        "WebFetch".to_owned(),
        "WebSearch".to_owned(),
        "Bash(curl *)".to_owned(),
        "Bash(wget *)".to_owned(),
        "Bash(ssh *)".to_owned(),
        "Bash(scp *)".to_owned(),
        "Bash(nc *)".to_owned(),
        // MCP tool execution.
        "mcp__*".to_owned(),
        "Mcp(*)".to_owned(),
        // Git metadata protection.
        "Write(.git/**)".to_owned(),
        "Write(**/.git/**)".to_owned(),
        "Edit(.git/**)".to_owned(),
        "Edit(**/.git/**)".to_owned(),
        "MultiEdit(.git/**)".to_owned(),
        "MultiEdit(**/.git/**)".to_owned(),
        // Secret files.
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
        "Edit(.env)".to_owned(),
        "Edit(.env.*)".to_owned(),
        "Edit(**/.env)".to_owned(),
        "Edit(**/.env.*)".to_owned(),
    ];

    if request.permission_mode == PermissionMode::ReadOnly {
        deny_rules.extend([
            "Write".to_owned(),
            "Edit".to_owned(),
            "MultiEdit".to_owned(),
            "NotebookEdit".to_owned(),
        ]);
    }

    let mut permissions = json!({ "deny": deny_rules });
    let mut allow: Vec<String> = Vec::new();
    if lets_writer_work_unasked(request) {
        allow.push("Bash".to_owned());
    }
    if !request.skills.is_empty() {
        allow.push("Skill".to_owned());
    }
    if request.permission_mode == PermissionMode::ReadOnly {
        allow.extend(
            crate::git_access::READ_COMMANDS
                .iter()
                .map(|command| format!("Bash({command}:*)")),
        );
    }
    if !allow.is_empty() {
        permissions["allow"] = json!(allow);
    }

    json!({
        "disableAllHooks": true,
        "hooks": {},
        "enableAllProjectMcpServers": false,
        // No "generated with" lines in commits or PRs unless a step rule asks.
        "attribution": { "commit": "", "pr": "" },
        "permissions": permissions
    })
}

struct ActiveClaudeTurn {
    turn_seq: u64,
    sender: RedactedEventSender,
    expected_schema: Option<Value>,
    session_started_emitted: bool,
    accumulated_text: String,
    /// Text streamed in parts that no complete message closed yet.
    streamed_text: String,
    streamed_reasoning: bool,
    last_reasoning: Option<String>,
    final_text: Option<String>,
    emitted_final_message: bool,
    tool_calls: HashMap<String, (String, Value)>,
    pending_requests: HashMap<String, Value>,
    done_tx: watch::Sender<bool>,
}

struct ClaudeLiveProcess {
    stdin: Arc<AsyncMutex<StdioJsonlWriter<ChildStdin>>>,
    child: Arc<AsyncMutex<SupervisedChild>>,
    _temp_dir: TempDir,
    active_turn: Arc<AsyncMutex<Option<ActiveClaudeTurn>>>,
    next_turn_seq: AtomicU64,
    provider_session_id: Arc<Mutex<Option<String>>>,
    alive: Arc<AtomicBool>,
    schema: Option<Value>,
    reader_task: JoinHandle<()>,
}

impl ClaudeLiveProcess {
    async fn shutdown(mut self) {
        self.alive.store(false, Ordering::SeqCst);
        {
            let mut guard = self.child.lock().await;
            guard.cancel().await;
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut self.reader_task).await;
        self.reader_task.abort();
        // Fail any turn that was still waiting on the process.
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
        // `_temp_dir` drops here, removing temporary settings files cleanly.
    }
}

impl Drop for ClaudeLiveProcess {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.reader_task.abort();
    }
}

struct ClaudeSessionState {
    request: SessionRequest,
    provider_session_id: Option<String>,
    live: Option<ClaudeLiveProcess>,
}

struct ClaudeProviderInner {
    binary: PathBuf,
    supervisor: ProcessSupervisor,
    max_line_bytes: usize,
    sessions: AsyncMutex<HashMap<SessionId, ClaudeSessionState>>,
    catalog: ModelCatalog,
}

/// [`AgentProvider`] implementation backed by a persistent Claude Code
/// `stream-json` process.
#[derive(Clone)]
pub struct ClaudeProvider {
    inner: Arc<ClaudeProviderInner>,
}

impl Default for ClaudeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeProvider {
    /// Creates a `ClaudeProvider` using `claude` from `PATH`.
    pub fn new() -> Self {
        Self::with_binary(DEFAULT_CLAUDE_BINARY)
    }

    /// Creates a `ClaudeProvider` using a custom executable path (tests and `debug-agent --binary`).
    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(ClaudeProviderInner {
                binary: binary.into(),
                supervisor: ProcessSupervisor::new(),
                max_line_bytes: DEFAULT_MAX_LINE_BYTES,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    /// Overrides the [`ProcessSupervisor`] used to spawn Claude Code processes.
    pub fn with_supervisor(self, supervisor: ProcessSupervisor) -> Self {
        Self {
            inner: Arc::new(ClaudeProviderInner {
                binary: self.inner.binary.clone(),
                supervisor,
                max_line_bytes: self.inner.max_line_bytes,
                sessions: AsyncMutex::new(HashMap::new()),
                catalog: ModelCatalog::default(),
            }),
        }
    }

    /// Overrides the per-line byte limit on Claude's stdout JSONL stream.
    pub fn with_max_line_bytes(self, max_line_bytes: usize) -> Self {
        Self {
            inner: Arc::new(ClaudeProviderInner {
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

impl AgentProvider for ClaudeProvider {
    fn id(&self) -> &str {
        "claude"
    }

    fn display_name(&self) -> &str {
        "Claude Code"
    }

    fn models(&self) -> Vec<ProviderModel> {
        self.inner.catalog.models_or(|| {
            vec![
                fallback_model("opus", "Opus", true),
                fallback_model("sonnet", "Sonnet", false),
                fallback_model("haiku", "Haiku", false),
            ]
        })
    }

    fn refresh_models(&self) -> BoxFuture<'_, ()> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            if inner.catalog.claim_refresh()
                && let Ok(models) = discover_claude_models(&inner.binary, &inner.supervisor).await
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
                &["auth", "status"],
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
            cost: true,
        }
    }

    fn open_session(
        &self,
        request: SessionRequest,
    ) -> BoxFuture<'_, Result<SessionHandle, AgentError>> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let id = format!("{KERN_HANDLE_PREFIX}{}", Ulid::generate());
            let mut sessions = inner.sessions.lock().await;
            sessions.insert(
                id.clone(),
                ClaudeSessionState {
                    request,
                    provider_session_id: None,
                    live: None,
                },
            );
            Ok(SessionHandle {
                id,
                provider: "claude".to_owned(),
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
            let mut sessions = inner.sessions.lock().await;
            // A handle of ours from before a restart: its conversation id is lost,
            // and `--resume` with our id would fail the turn. The caller opens a
            // new session instead.
            if is_kern_handle(&session_id) && !sessions.contains_key(&session_id) {
                return Err(AgentError::SessionNotFound(session_id));
            }
            // A handle from `open_session` is ours: the CLI only knows the id it gave
            // the conversation, so that one is kept.
            let mut cli_id = None;
            if let Some(prev) = sessions.remove(&session_id) {
                cli_id = prev.provider_session_id;
                if let Some(live) = prev.live {
                    cli_id = lock_opt(&live.provider_session_id).or(cli_id);
                    live.shutdown().await;
                }
            }
            sessions.insert(
                session_id.clone(),
                ClaudeSessionState {
                    request,
                    provider_session_id: cli_id.or_else(|| Some(session_id.clone())),
                    live: None,
                },
            );
            Ok(SessionHandle {
                id: session_id,
                provider: "claude".to_owned(),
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
            let (stdin, active_turn_slot, effective_timeout, turn_seq, mut done_rx, stream) = {
                let mut sessions = inner.sessions.lock().await;
                let state = sessions
                    .get_mut(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;

                let effective_schema = input
                    .output_schema
                    .clone()
                    .or_else(|| state.request.output_schema.clone());
                let effective_timeout = input.timeout.unwrap_or(state.request.timeout);

                // Checked before anything else: respawning would kill the live turn.
                if let Some(live) = &state.live
                    && live.active_turn.lock().await.is_some()
                {
                    return Err(AgentError::TurnAlreadyActive(session_id.clone()));
                }

                // Sync any provider-assigned session id discovered during prior turns.
                if let Some(live) = &state.live {
                    let latest_sid = lock_opt(&live.provider_session_id);
                    if latest_sid.is_some() {
                        state.provider_session_id = latest_sid;
                    }
                }

                let need_spawn = match &state.live {
                    None => true,
                    Some(live) => {
                        !live.alive.load(Ordering::SeqCst) || live.schema != effective_schema
                    }
                };

                if need_spawn {
                    if let Some(old_live) = state.live.take() {
                        old_live.shutdown().await;
                    }
                    let live = spawn_claude_live_process(
                        &inner,
                        &state.request,
                        state.provider_session_id.as_deref(),
                        effective_schema.as_ref(),
                        session_id.clone(),
                    )
                    .await?;
                    state.live = Some(live);
                }

                let live = state.live.as_ref().ok_or_else(|| {
                    AgentError::TransportClosed("claude live process missing".to_owned())
                })?;

                let turn_seq = live.next_turn_seq.fetch_add(1, Ordering::SeqCst) + 1;
                let (done_tx, done_rx) = watch::channel(false);
                let (sender, stream) =
                    RedactedEventSender::channel(state.request.redactor.clone(), 64);

                {
                    let mut turn_guard = live.active_turn.lock().await;
                    if turn_guard.is_some() {
                        return Err(AgentError::TurnAlreadyActive(session_id.clone()));
                    }
                    *turn_guard = Some(ActiveClaudeTurn {
                        turn_seq,
                        sender,
                        expected_schema: effective_schema,
                        session_started_emitted: false,
                        accumulated_text: String::new(),
                        streamed_text: String::new(),
                        streamed_reasoning: false,
                        last_reasoning: None,
                        final_text: None,
                        emitted_final_message: false,
                        tool_calls: HashMap::new(),
                        pending_requests: HashMap::new(),
                        done_tx,
                    });
                }

                (
                    Arc::clone(&live.stdin),
                    Arc::clone(&live.active_turn),
                    effective_timeout,
                    turn_seq,
                    done_rx,
                    stream,
                )
            };

            let user_msg = json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": input.prompt,
                }
            });

            if let Err(err) = write_claude_stdin(&stdin, &user_msg).await {
                let failed_turn = {
                    let mut guard = active_turn_slot.lock().await;
                    if guard.as_ref().is_some_and(|t| t.turn_seq == turn_seq) {
                        guard.take()
                    } else {
                        None
                    }
                };
                if let Some(mut turn) = failed_turn {
                    let _ = turn
                        .sender
                        .send(AgentEvent::TurnFailed {
                            error_class: err.error_class(),
                            message: err.to_string(),
                            reset_at: None,
                            exit_code: None,
                        })
                        .await;
                    turn.sender.finish().await;
                    let _ = turn.done_tx.send(true);
                }
                return Ok(stream);
            }

            // Enforce per-turn timeout without blocking `start_turn`.
            // `watch::Receiver::wait_for` observes completions that happened before
            // this task is first polled, and `turn_seq` prevents cancelling any later turn.
            let stdin_timeout = Arc::clone(&stdin);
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
                        let interrupt_msg = build_interrupt_control_request();
                        let _ = write_claude_stdin(&stdin_timeout, &interrupt_msg).await;
                        let _ = turn
                            .sender
                            .send(AgentEvent::TurnFailed {
                                error_class: ErrorClass::Transient,
                                message: format!(
                                    "claude turn timed out after {effective_timeout:?}"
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
            let stdin = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                let live = state.live.as_ref().ok_or_else(|| {
                    AgentError::InvalidRequest(
                        "cannot steer before a Claude turn has started".to_owned(),
                    )
                })?;
                if !live.alive.load(Ordering::SeqCst) {
                    return Err(AgentError::TransportClosed(
                        "claude live process is no longer running".to_owned(),
                    ));
                }
                Arc::clone(&live.stdin)
            };

            let payload = json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": message,
                }
            });
            write_claude_stdin(&stdin, &payload).await
        })
    }

    fn interrupt_turn(&self, session: &SessionHandle) -> BoxFuture<'_, Result<(), AgentError>> {
        let session_id = session.id.clone();
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            let stdin = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                match &state.live {
                    Some(live) if live.alive.load(Ordering::SeqCst) => {
                        Some(Arc::clone(&live.stdin))
                    }
                    _ => None,
                }
            };

            if let Some(stdin) = stdin {
                let msg = build_interrupt_control_request();
                write_claude_stdin(&stdin, &msg).await?;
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
            let (stdin, original_input) = {
                let sessions = inner.sessions.lock().await;
                let state = sessions
                    .get(&session_id)
                    .ok_or_else(|| AgentError::SessionNotFound(session_id.clone()))?;
                let live = state.live.as_ref().ok_or_else(|| {
                    AgentError::TransportClosed("claude live process is not running".to_owned())
                })?;
                let original_input = {
                    let mut turn_guard = live.active_turn.lock().await;
                    turn_guard
                        .as_mut()
                        .and_then(|t| t.pending_requests.remove(&response.request_id))
                };
                (Arc::clone(&live.stdin), original_input)
            };

            let inner_response = match response.decision {
                AgentRequestDecision::Approve => {
                    let updated_input = response
                        .payload
                        .or(original_input)
                        .unwrap_or_else(|| json!({}));
                    json!({
                        "behavior": "allow",
                        "updatedInput": updated_input,
                    })
                }
                AgentRequestDecision::Deny => {
                    let message = response
                        .text
                        .unwrap_or_else(|| "Permission denied by user".to_owned());
                    json!({
                        "behavior": "deny",
                        "message": message,
                    })
                }
                AgentRequestDecision::Answer => {
                    let updated_input = response.payload.unwrap_or_else(|| {
                        json!({
                            "answer": response.text.unwrap_or_default()
                        })
                    });
                    json!({
                        "behavior": "allow",
                        "updatedInput": updated_input,
                    })
                }
            };

            let control_response = json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": response.request_id,
                    "response": inner_response,
                }
            });

            write_claude_stdin(&stdin, &control_response).await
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
                    if let Some(live) = state.live {
                        live.shutdown().await;
                    }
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

fn build_interrupt_control_request() -> Value {
    json!({
        "type": "control_request",
        "request_id": format!("ctrl-{}", Ulid::generate()),
        "request": {
            "subtype": "interrupt",
        }
    })
}

async fn write_claude_stdin(
    stdin: &Arc<AsyncMutex<StdioJsonlWriter<ChildStdin>>>,
    payload: &Value,
) -> Result<(), AgentError> {
    let mut writer = stdin.lock().await;
    writer.write_json(payload).await.map_err(|err| {
        AgentError::TransportClosed(format!("failed to write to claude stdin: {err}"))
    })
}

async fn create_claude_temp_dir() -> Result<TempDir, AgentError> {
    tokio::task::spawn_blocking(|| {
        tempfile::Builder::new()
            .prefix("kern-claude-settings-")
            .tempdir()
    })
    .await
    .map_err(|err| AgentError::Io(std::io::Error::other(err.to_string())))?
    .map_err(AgentError::from)
}

async fn spawn_claude_live_process(
    inner: &ClaudeProviderInner,
    request: &SessionRequest,
    resume_session_id: Option<&str>,
    output_schema: Option<&Value>,
    fallback_session_id: String,
) -> Result<ClaudeLiveProcess, AgentError> {
    let temp_dir = create_claude_temp_dir().await?;
    let settings_path = temp_dir.path().join("settings.json");
    let mcp_config_path = temp_dir.path().join("mcp.json");

    let plan = build_claude_launch_plan(
        request,
        &settings_path,
        &mcp_config_path,
        resume_session_id,
        output_schema,
    );

    let settings_bytes = serde_json::to_vec_pretty(&plan.settings)?;
    tokio::fs::write(&settings_path, settings_bytes).await?;
    let mcp_bytes = serde_json::to_vec_pretty(&plan.mcp_config)?;
    tokio::fs::write(&mcp_config_path, mcp_bytes).await?;
    for (path, text) in &plan.skill_files {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(path, text).await?;
    }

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
                crate::filesystem_sandbox::CliState::Claude,
            )
        })
        .transpose()?;
    spec.args = plan.args;
    spec.env_policy = request.env_policy.clone();
    spec.env_overrides = request.env_overrides.clone();
    spec.stdin = StdioConfig::Piped;
    spec.stdout = StdioConfig::Piped;
    spec.stderr = StdioConfig::Piped;

    let mut child = inner.supervisor.spawn(spec)?;
    let stdin_pipe = child
        .take_stdin()
        .ok_or_else(|| AgentError::InvalidRequest("claude child stdin was not piped".to_owned()))?;
    let stdout_pipe = child.take_stdout().ok_or_else(|| {
        AgentError::InvalidRequest("claude child stdout was not piped".to_owned())
    })?;
    let stderr_pipe = child.take_stderr();

    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(err) = stderr_pipe {
            let _ = err.take(256 * 1024).read_to_end(&mut buf).await;
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let stdin = Arc::new(AsyncMutex::new(StdioJsonlWriter::new(stdin_pipe)));
    let child_arc = Arc::new(AsyncMutex::new(child));
    let active_turn: Arc<AsyncMutex<Option<ActiveClaudeTurn>>> = Arc::new(AsyncMutex::new(None));
    let provider_session_id = Arc::new(Mutex::new(resume_session_id.map(str::to_owned)));
    let model = Arc::new(Mutex::new(request.model.clone()));
    let alive = Arc::new(AtomicBool::new(true));

    let reader_task = tokio::spawn(run_claude_reader_loop(
        StdioJsonlReader::new(stdout_pipe, inner.max_line_bytes),
        stderr_task,
        Arc::clone(&active_turn),
        Arc::clone(&provider_session_id),
        Arc::clone(&model),
        Arc::clone(&alive),
        fallback_session_id,
    ));

    Ok(ClaudeLiveProcess {
        stdin,
        child: child_arc,
        _temp_dir: temp_dir,
        active_turn,
        next_turn_seq: AtomicU64::new(0),
        provider_session_id,
        alive,
        schema: output_schema.cloned(),
        reader_task,
    })
}

async fn run_claude_reader_loop(
    mut reader: StdioJsonlReader<tokio::process::ChildStdout>,
    stderr_task: JoinHandle<String>,
    active_turn: Arc<AsyncMutex<Option<ActiveClaudeTurn>>>,
    provider_session_id: Arc<Mutex<Option<String>>>,
    model: Arc<Mutex<Option<String>>>,
    alive: Arc<AtomicBool>,
    fallback_session_id: String,
) {
    let exit_err: Option<AgentError> = loop {
        match reader.read_line_bounded().await {
            Ok(Some(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(value) => {
                        process_claude_line(
                            &value,
                            &active_turn,
                            &provider_session_id,
                            &model,
                            &fallback_session_id,
                        )
                        .await;
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "ignoring non-JSON stdout line from claude");
                    }
                }
            }
            Ok(None) => break None,
            Err(err) => break Some(err),
        }
    };

    alive.store(false, Ordering::SeqCst);

    let stderr_text = tokio::time::timeout(Duration::from_millis(250), stderr_task)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();

    // If a turn is still active when stdout closes or errors, fail it cleanly.
    if let Some(mut turn) = active_turn.lock().await.take() {
        let (error_class, message, reset_at) = if let Some(err) = exit_err {
            (err.error_class(), err.to_string(), None)
        } else if !stderr_text.trim().is_empty() {
            let trimmed = stderr_text.trim().to_owned();
            let (class, reset) = classify_provider_error(&trimmed, None, None);
            (class, trimmed, reset)
        } else {
            (
                ErrorClass::Agent,
                "claude process exited before completing the turn".to_owned(),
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

async fn process_claude_line(
    value: &Value,
    active_turn: &Arc<AsyncMutex<Option<ActiveClaudeTurn>>>,
    provider_session_id: &Arc<Mutex<Option<String>>>,
    model_slot: &Arc<Mutex<Option<String>>>,
    fallback_session_id: &str,
) {
    let Some(obj) = value.as_object() else {
        return;
    };

    if let Some(sid) = extract_str(obj, &["session_id", "sessionId"]) {
        set_opt(provider_session_id, sid.to_owned());
    }
    if let Some(model) = extract_str(obj, &["model"]) {
        set_opt(model_slot, model.to_owned());
    }

    let event_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let subtype = obj.get("subtype").and_then(Value::as_str).unwrap_or("");

    let mut turn_guard = active_turn.lock().await;
    let Some(turn) = turn_guard.as_mut() else {
        return;
    };
    // A tool input being written produces no event but is work; a ping is not.
    if obj
        .get("event")
        .and_then(|e| e.get("type"))
        .and_then(Value::as_str)
        != Some("ping")
    {
        turn.sender.touch();
    }

    match event_type {
        "system" => {
            if subtype == "init" || lock_opt(provider_session_id).is_some() {
                ensure_claude_session_started(
                    turn,
                    provider_session_id,
                    model_slot,
                    fallback_session_id,
                )
                .await;
            }
        }
        "stream_event" => {
            if let Some(inner_ev) = obj.get("event").and_then(Value::as_object) {
                handle_claude_stream_event(
                    inner_ev,
                    turn,
                    provider_session_id,
                    model_slot,
                    fallback_session_id,
                )
                .await;
            }
        }
        "content_block_delta" => {
            handle_claude_stream_event(
                obj,
                turn,
                provider_session_id,
                model_slot,
                fallback_session_id,
            )
            .await;
        }
        "assistant" => {
            ensure_claude_session_started(
                turn,
                provider_session_id,
                model_slot,
                fallback_session_id,
            )
            .await;
            handle_claude_assistant(obj, subtype, turn).await;
        }
        "user" => {
            ensure_claude_session_started(
                turn,
                provider_session_id,
                model_slot,
                fallback_session_id,
            )
            .await;
            handle_claude_user_tool_results(obj, turn).await;
        }
        "control_request" => {
            ensure_claude_session_started(
                turn,
                provider_session_id,
                model_slot,
                fallback_session_id,
            )
            .await;
            handle_claude_control_request(obj, turn).await;
        }
        "control_response" => {}
        "rate_limit_event" => {
            if let Some(warning) = crate::usage_warning::claude_usage_warning(obj) {
                let _ = turn.sender.send(warning).await;
            }
        }
        "result" => {
            ensure_claude_session_started(
                turn,
                provider_session_id,
                model_slot,
                fallback_session_id,
            )
            .await;

            // Finish and remove the active turn without stopping the live process.
            if let Some(mut finished_turn) = turn_guard.take() {
                handle_claude_result(
                    obj,
                    subtype,
                    &mut finished_turn,
                    provider_session_id,
                    fallback_session_id,
                )
                .await;
                finished_turn.sender.finish().await;
                let _ = finished_turn.done_tx.send(true);
            }
        }
        "error" => {
            if let Some(mut finished_turn) = turn_guard.take() {
                let message = extract_claude_error_message(obj);
                let code = extract_str(obj, &["code", "error_code"]);
                let explicit_reset = extract_reset_field(obj);
                let (error_class, reset_at) =
                    classify_provider_error(&message, code, explicit_reset);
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

async fn ensure_claude_session_started(
    turn: &mut ActiveClaudeTurn,
    provider_session_id: &Arc<Mutex<Option<String>>>,
    model_slot: &Arc<Mutex<Option<String>>>,
    fallback_session_id: &str,
) {
    if !turn.session_started_emitted {
        turn.session_started_emitted = true;
        let sid = lock_opt(provider_session_id).unwrap_or_else(|| fallback_session_id.to_owned());
        let model = lock_opt(model_slot);
        let _ = turn
            .sender
            .send(AgentEvent::SessionStarted {
                session_id: sid,
                provider: "claude".to_owned(),
                model,
            })
            .await;
    }
}

async fn handle_claude_stream_event(
    obj: &Map<String, Value>,
    turn: &mut ActiveClaudeTurn,
    provider_session_id: &Arc<Mutex<Option<String>>>,
    model_slot: &Arc<Mutex<Option<String>>>,
    fallback_session_id: &str,
) {
    let ev_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if ev_type == "content_block_delta" || obj.get("delta").is_some() {
        ensure_claude_session_started(turn, provider_session_id, model_slot, fallback_session_id)
            .await;
        let Some(delta) = obj.get("delta") else {
            return;
        };
        if let Some(text) = delta.get("text").and_then(Value::as_str) {
            push_claude_text(turn, text).await;
        }
        // `thinking_delta` carries the summary Claude shows to its clients.
        if let Some(thinking) = delta.get("thinking").and_then(Value::as_str)
            && !thinking.is_empty()
        {
            turn.streamed_reasoning = true;
            let _ = turn
                .sender
                .send(AgentEvent::ReasoningDelta {
                    text: thinking.to_owned(),
                })
                .await;
        }
    }
}

async fn push_claude_text(turn: &mut ActiveClaudeTurn, text: &str) {
    if text.is_empty() {
        return;
    }
    turn.streamed_text.push_str(text);
    turn.accumulated_text.push_str(text);
    let _ = turn
        .sender
        .send(AgentEvent::MessageDelta {
            text: text.to_owned(),
        })
        .await;
}

/// Closes one text of the reply. The CLI repeats in full what it already streamed
/// in parts, and sometimes repeats the whole message.
async fn close_claude_text(turn: &mut ActiveClaudeTurn, text: String) {
    if text.is_empty() {
        return;
    }
    let streamed = !std::mem::take(&mut turn.streamed_text).is_empty();
    if !streamed && turn.final_text.as_deref() == Some(text.as_str()) {
        return;
    }
    if !streamed {
        let _ = turn
            .sender
            .send(AgentEvent::MessageDelta { text: text.clone() })
            .await;
    }
    turn.accumulated_text.clone_from(&text);
    turn.final_text = Some(text.clone());
    if turn.expected_schema.is_none() {
        turn.emitted_final_message = true;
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

async fn close_claude_reasoning(turn: &mut ActiveClaudeTurn, text: &str) {
    if text.is_empty() {
        return;
    }
    if !std::mem::take(&mut turn.streamed_reasoning) {
        if turn.last_reasoning.as_deref() == Some(text) {
            return;
        }
        let _ = turn
            .sender
            .send(AgentEvent::ReasoningDelta {
                text: text.to_owned(),
            })
            .await;
    }
    turn.last_reasoning = Some(text.to_owned());
    let _ = turn
        .sender
        .send(AgentEvent::Reasoning {
            text: text.to_owned(),
        })
        .await;
}

/// `TodoWrite` is how Claude keeps its plan.
fn claude_plan(input: &Value) -> Option<Vec<PlanEntry>> {
    let todos = input.get("todos")?.as_array()?;
    Some(
        todos
            .iter()
            .filter_map(|todo| {
                let text = todo.get("content").and_then(Value::as_str)?.to_owned();
                let status = match todo.get("status").and_then(Value::as_str) {
                    Some("completed") => PlanStatus::Completed,
                    Some("in_progress") => PlanStatus::InProgress,
                    _ => PlanStatus::Pending,
                };
                Some(PlanEntry { text, status })
            })
            .collect(),
    )
}

async fn handle_claude_assistant(
    obj: &Map<String, Value>,
    subtype: &str,
    turn: &mut ActiveClaudeTurn,
) {
    let is_delta = obj.get("delta").and_then(Value::as_bool).unwrap_or(false) || subtype == "delta";
    if is_delta {
        if let Some(text) = obj.get("text").and_then(Value::as_str) {
            push_claude_text(turn, text).await;
        }
        return;
    }

    if let Some(blocks) = obj
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    {
        let mut combined_text = String::new();
        for block in blocks {
            let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
            match block_type {
                "text" => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        combined_text.push_str(text);
                    }
                }
                "thinking" => {
                    if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                        close_claude_reasoning(turn, text).await;
                    }
                }
                "tool_use" => {
                    // What was said before the tool closes before the tool starts.
                    close_claude_text(turn, std::mem::take(&mut combined_text)).await;
                    let call_id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("tool-call")
                        .to_owned();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown_tool")
                        .to_owned();
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    turn.tool_calls
                        .insert(call_id.clone(), (name.clone(), input.clone()));
                    let plan = (name == "TodoWrite").then(|| claude_plan(&input)).flatten();
                    let _ = turn
                        .sender
                        .send(AgentEvent::ToolStarted {
                            call_id,
                            name,
                            input,
                        })
                        .await;
                    if let Some(entries) = plan {
                        let _ = turn.sender.send(AgentEvent::PlanUpdated { entries }).await;
                    }
                }
                _ => {}
            }
        }
        close_claude_text(turn, combined_text).await;
    } else if let Some(text) = obj.get("text").and_then(Value::as_str)
        && !text.is_empty()
    {
        if std::mem::take(&mut turn.streamed_text).is_empty() {
            let _ = turn
                .sender
                .send(AgentEvent::MessageDelta {
                    text: text.to_owned(),
                })
                .await;
        }
        turn.accumulated_text = text.to_owned();
        turn.final_text = Some(text.to_owned());
    }
}

async fn handle_claude_user_tool_results(obj: &Map<String, Value>, turn: &mut ActiveClaudeTurn) {
    let Some(blocks) = obj
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
    else {
        return;
    };

    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let call_id = block
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or("tool-call")
            .to_owned();
        let (name, input) = turn
            .tool_calls
            .remove(&call_id)
            .unwrap_or_else(|| ("tool".to_owned(), Value::Null));
        let output = block.get("content").cloned().unwrap_or(Value::Null);
        let is_error = block
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let _ = turn
            .sender
            .send(AgentEvent::ToolFinished {
                call_id,
                name: name.clone(),
                output,
                is_error,
            })
            .await;

        if !is_error && let Some((path, kind)) = infer_claude_file_change(&name, &input) {
            let _ = turn
                .sender
                .send(AgentEvent::FileChanged { path, kind })
                .await;
        }
    }
}

fn infer_claude_file_change(tool_name: &str, input: &Value) -> Option<(String, FileChangeKind)> {
    let kind = match tool_name {
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => FileChangeKind::Modified,
        other if other.eq_ignore_ascii_case("delete") => FileChangeKind::Deleted,
        other if other.eq_ignore_ascii_case("create") => FileChangeKind::Created,
        _ => return None,
    };
    let path = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)?;
    Some((path.to_owned(), kind))
}

async fn handle_claude_control_request(obj: &Map<String, Value>, turn: &mut ActiveClaudeTurn) {
    let request_id = extract_str(obj, &["request_id", "requestId"])
        .unwrap_or("ctrl-req")
        .to_owned();
    let req_body = obj.get("request").cloned().unwrap_or(Value::Null);
    let subtype = req_body
        .get("subtype")
        .and_then(Value::as_str)
        .unwrap_or("");

    if subtype == "can_use_tool" || !subtype.is_empty() {
        let tool_name = req_body
            .get("tool_name")
            .or_else(|| req_body.get("toolName"))
            .and_then(Value::as_str)
            .unwrap_or("tool");
        let input = req_body.get("input").cloned().unwrap_or_else(|| json!({}));
        let details = permission_details(&req_body, &input);

        turn.pending_requests.insert(request_id.clone(), input);

        let _ = turn
            .sender
            .send(AgentEvent::Request {
                request_id,
                kind: AgentRequestKind::Permission,
                title: format!("Allow {tool_name}"),
                details,
                payload: req_body,
            })
            .await;
    }
}

/// What the person reads before approving a tool call. The exact command or path
/// comes first: Claude's `description` is a display summary it may cut short, which
/// hides the part of a path that says which repository is touched.
fn permission_details(req_body: &Value, input: &Value) -> Option<String> {
    ["command", "file_path"]
        .iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
        .or_else(|| req_body.get("description").and_then(Value::as_str))
        .map(str::to_owned)
}

async fn handle_claude_result(
    obj: &Map<String, Value>,
    subtype: &str,
    turn: &mut ActiveClaudeTurn,
    provider_session_id: &Arc<Mutex<Option<String>>>,
    fallback_session_id: &str,
) {
    if let Some(usage_event) = parse_claude_usage(obj) {
        let _ = turn.sender.send(usage_event).await;
    }

    let is_error = obj
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || subtype == "error"
        || subtype.starts_with("error_")
        || subtype == "interrupted";

    if is_error {
        let message = extract_claude_error_message(obj);
        if subtype == "interrupted" {
            let _ = turn
                .sender
                .send(AgentEvent::TurnFailed {
                    error_class: ErrorClass::Fatal,
                    message,
                    reset_at: None,
                    exit_code: None,
                })
                .await;
            return;
        }
        let code = extract_str(obj, &["code", "error_code"]);
        let explicit_reset = extract_reset_field(obj);
        let (error_class, reset_at) = classify_provider_error(&message, code, explicit_reset);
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

    let final_text = obj
        .get("result")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| turn.final_text.clone())
        .unwrap_or_else(|| turn.accumulated_text.clone());

    let resolved_sid =
        lock_opt(provider_session_id).unwrap_or_else(|| fallback_session_id.to_owned());

    if let Some(schema) = &turn.expected_schema {
        let validated = if let Some(structured) = obj.get("structured_output")
            && !structured.is_null()
        {
            match validate_json_schema(schema, structured) {
                Ok(()) => Ok(structured.clone()),
                Err(errs) => Err(errs),
            }
        } else {
            extract_and_validate(&final_text, schema)
        };

        match validated {
            Ok(val) => {
                let text_for_msg = if final_text.is_empty() {
                    serde_json::to_string(&val).unwrap_or_default()
                } else {
                    final_text
                };
                let _ = turn
                    .sender
                    .send(AgentEvent::Message {
                        role: MessageRole::Assistant,
                        text: text_for_msg.clone(),
                        structured_output: Some(val.clone()),
                    })
                    .await;
                let _ = turn
                    .sender
                    .send(AgentEvent::TurnCompleted {
                        session_id: resolved_sid,
                        final_text: text_for_msg,
                        structured_output: Some(val),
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

    if !turn.emitted_final_message && !final_text.is_empty() {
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
            session_id: resolved_sid,
            final_text,
            structured_output: None,
        })
        .await;
}

fn parse_claude_usage(obj: &Map<String, Value>) -> Option<AgentEvent> {
    let usage = obj.get("usage").and_then(Value::as_object);
    let input_tokens = usage.and_then(|u| u.get("input_tokens").and_then(Value::as_u64));
    let output_tokens = usage.and_then(|u| u.get("output_tokens").and_then(Value::as_u64));
    let cache_read_tokens = usage.and_then(|u| {
        u.get("cache_read_input_tokens")
            .or_else(|| u.get("cache_read_tokens"))
            .and_then(Value::as_u64)
    });
    let cache_write_tokens = usage.and_then(|u| {
        u.get("cache_creation_input_tokens")
            .or_else(|| u.get("cache_write_tokens"))
            .and_then(Value::as_u64)
    });
    let cost_usd = obj
        .get("total_cost_usd")
        .or_else(|| obj.get("cost_usd"))
        .or_else(|| usage.and_then(|u| u.get("total_cost_usd").or_else(|| u.get("cost_usd"))))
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

fn extract_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            return Some(val);
        }
    }
    None
}

fn extract_claude_error_message(obj: &Map<String, Value>) -> String {
    if let Some(msg) = extract_str(obj, &["message", "error", "result"]) {
        return msg.to_owned();
    }
    if let Some(err_obj) = obj.get("error").and_then(Value::as_object)
        && let Some(msg) = extract_str(err_obj, &["message", "detail"])
    {
        return msg.to_owned();
    }
    if let Some(errors) = obj.get("errors").and_then(Value::as_array)
        && let Some(first) = errors.first().and_then(Value::as_str)
    {
        return first.to_owned();
    }
    "claude reported an error".to_owned()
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

#[cfg(test)]
mod permission_details_tests {
    use super::permission_details;
    use serde_json::json;

    #[test]
    fn prefers_the_full_command_over_a_cut_description() {
        let input = json!({ "command": "cd /wt/abrazo/FEAT-004/tripwise; ls" });
        let req = json!({
            "description": "cd /wt/abrazo/FE\u{2026}",
            "input": input.clone(),
        });
        assert_eq!(
            permission_details(&req, &input).as_deref(),
            Some("cd /wt/abrazo/FEAT-004/tripwise; ls")
        );
    }

    #[test]
    fn uses_the_file_path_then_the_description() {
        let input = json!({ "file_path": "/wt/repo/src/a.ts" });
        let req = json!({ "description": "Edit a.ts" });
        assert_eq!(
            permission_details(&req, &input).as_deref(),
            Some("/wt/repo/src/a.ts")
        );
        let req = json!({ "description": "Fetch a page" });
        assert_eq!(
            permission_details(&req, &json!({})).as_deref(),
            Some("Fetch a page")
        );
    }
}

#[cfg(test)]
mod chat_permission_tests {
    use std::path::Path;

    use super::build_claude_launch_plan;
    use crate::contract::{PermissionMode, SessionRequest};

    fn plan_for(role: &str, mode: PermissionMode) -> super::ClaudeLaunchPlan {
        let mut request = SessionRequest::new(role, "/repo");
        request.permission_mode = mode;
        request.sandbox_profile = Some("(version 1)".to_owned());
        build_claude_launch_plan(&request, Path::new("s"), Path::new("m"), None, None)
    }

    #[test]
    fn a_writer_without_a_sandbox_is_never_approved_unasked() {
        // Auto-approving `Bash` is only safe while the OS confines the writes.
        for role in ["chat", "developer", "reviewer"] {
            let mut request = SessionRequest::new(role, "/repo");
            request.permission_mode = PermissionMode::WorkspaceWrite;
            let plan =
                build_claude_launch_plan(&request, Path::new("s"), Path::new("m"), None, None);
            assert!(
                !plan.args.iter().any(|arg| arg == "--permission-mode"),
                "{role}"
            );
            assert!(
                plan.settings["permissions"].get("allow").is_none(),
                "{role}"
            );
        }
    }

    #[test]
    fn a_chat_that_can_write_accepts_edits_and_commands() {
        let plan = plan_for("chat", PermissionMode::WorkspaceWrite);
        let flag = plan.args.iter().position(|arg| arg == "--permission-mode");
        assert_eq!(
            flag.and_then(|index| plan.args.get(index + 1))
                .map(String::as_str),
            Some("acceptEdits")
        );
        assert_eq!(plan.settings["permissions"]["allow"][0], "Bash");
        // What the sandbox rules forbid stays forbidden; git is open.
        let deny = plan.settings["permissions"]["deny"].to_string();
        assert!(deny.contains("Bash(curl *)"));
        assert!(!deny.contains("git push") && !deny.contains("git fetch"));
    }

    #[test]
    fn commits_and_prs_carry_no_attribution_line() {
        let plan = plan_for("developer", PermissionMode::WorkspaceWrite);
        assert_eq!(plan.settings["attribution"]["commit"], "");
        assert_eq!(plan.settings["attribution"]["pr"], "");
    }

    #[test]
    fn a_task_writer_in_its_worktree_works_unasked_too() {
        for role in ["developer", "reviewer"] {
            let plan = plan_for(role, PermissionMode::WorkspaceWrite);
            assert!(plan.args.iter().any(|arg| arg == "acceptEdits"), "{role}");
            let deny = plan.settings["permissions"]["deny"].to_string();
            assert!(!deny.contains("git push"), "{role}");
        }
    }

    #[test]
    fn the_debug_agent_keeps_asking() {
        let plan = plan_for("debug-agent", PermissionMode::WorkspaceWrite);
        assert!(!plan.args.iter().any(|arg| arg == "--permission-mode"));
        assert!(plan.settings["permissions"].get("allow").is_none());
    }

    #[test]
    fn read_only_roles_read_git_and_refuse_the_rest_unasked() {
        for role in ["architect", "chat"] {
            let plan = plan_for(role, PermissionMode::ReadOnly);
            let flag = plan.args.iter().position(|arg| arg == "--permission-mode");
            assert_eq!(
                flag.and_then(|index| plan.args.get(index + 1))
                    .map(String::as_str),
                Some("dontAsk"),
                "{role}"
            );
            let tools = plan.args.iter().position(|arg| arg == "--tools");
            assert_eq!(
                tools
                    .and_then(|index| plan.args.get(index + 1))
                    .map(String::as_str),
                Some("Read,Glob,Grep,Bash")
            );
            let allow = plan.settings["permissions"]["allow"].to_string();
            assert!(allow.contains("Bash(git log:*)") && allow.contains("Bash(gh pr view:*)"));
            assert!(!allow.contains("\"Bash\""));
            let deny = plan.settings["permissions"]["deny"].to_string();
            assert!(deny.contains("\"Write\"") && !deny.contains("\"Bash\""));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod skill_tests {
    use std::path::Path;

    use super::build_claude_launch_plan;
    use crate::contract::{AgentSkill, PermissionMode, SessionRequest};

    fn board() -> AgentSkill {
        AgentSkill {
            name: "plan-on-board".to_owned(),
            description: "Use it for a large request: several results.".to_owned(),
            body: "End with the marker.".to_owned(),
        }
    }

    #[test]
    fn skills_go_in_a_plugin_next_to_the_settings() {
        let mut request = SessionRequest::new("chat", "/repo");
        request.skills = vec![board()];
        let plan = build_claude_launch_plan(
            &request,
            Path::new("/tmp/kern/settings.json"),
            Path::new("/tmp/kern/mcp.json"),
            None,
            None,
        );
        let at = plan
            .args
            .iter()
            .position(|arg| arg == "--plugin-dir")
            .unwrap();
        assert_eq!(plan.args[at + 1], "/tmp/kern/kern-skills");
        // Read-only sessions may still load the skill.
        let tools = plan.args.iter().position(|arg| arg == "--tools").unwrap();
        assert!(plan.args[tools + 1].ends_with(",Skill"));
        assert_eq!(plan.settings["permissions"]["allow"][0], "Skill");
        let (path, text) = &plan.skill_files[1];
        assert_eq!(
            path,
            Path::new("/tmp/kern/kern-skills/skills/plan-on-board/SKILL.md")
        );
        assert!(text.starts_with(
            "---\nname: \"plan-on-board\"\ndescription: \"Use it for a large request: several results.\"\n---\n"
        ));
        assert!(
            plan.skill_files[0]
                .0
                .ends_with(".claude-plugin/plugin.json")
        );
    }

    #[test]
    fn without_skills_nothing_changes() {
        let mut request = SessionRequest::new("chat", "/repo");
        request.permission_mode = PermissionMode::ReadOnly;
        let plan = build_claude_launch_plan(&request, Path::new("s"), Path::new("m"), None, None);
        assert!(!plan.args.iter().any(|arg| arg == "--plugin-dir"));
        assert!(plan.skill_files.is_empty());
    }

    #[test]
    fn other_providers_read_the_skill_in_the_instructions() {
        let mut request = SessionRequest::new("chat", "/repo");
        request.instructions = "Base.".to_owned();
        assert_eq!(request.instructions_with_skills(), "Base.");
        request.skills = vec![board()];
        let text = request.instructions_with_skills();
        assert!(text.starts_with("Base.\n\n# Skills"));
        assert!(text.contains("## Skill: plan-on-board\n\nUse when: Use it for a large request"));
        assert!(text.ends_with("End with the marker."));
    }
}
