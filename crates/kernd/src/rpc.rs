//! JSON-RPC dispatch for one WebSocket connection, built on the `protocol`
//! crate. It turns incoming frames into [`Outcome`]s and never touches the socket.

use std::collections::BTreeSet;
use std::path::PathBuf;

use protocol::methods::{self, Method, Ping, Pong};
use protocol::{
    DetectedRepository, ErrorResponse, FeatureStatus, HandshakeParams, HandshakeResult,
    HumanTaskItem, HumanTaskKind, HumanTaskOption, HumanTaskResponse, HumanTaskStatus,
    InboxListParams, InboxListResult, Incoming, PROTOCOL_VERSION, PackageManager,
    ProviderAuthState, ProviderCapabilitiesInfo, ProviderInfo, ProviderModelInfo,
    ProviderStatusNoteInfo, ProvidersListResult, ProvidersRefreshResult, RepoAddParams,
    RepoCommands, RepoRemoveParams, RepoRemoveResult, RepoStack, RepositoryConfig, RepositoryInput,
    RepositoryUpdate, RequestId, RpcError, SubscriptionParams, SubscriptionResult, SuccessResponse,
    SystemInfoResult, TaskGetParams, TaskRespondParams, TaskRespondResult, Topic,
    WorkspaceCreateParams, WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult,
    WorkspaceGetParams, WorkspaceListResult, WorkspaceSummary, WorkspaceUpdateParams, classify,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::VERSION;
use crate::chat::ChatService;
use crate::energy::EnergySupervisor;
use crate::events::EventBus;
use crate::feature_rpc::{BusEngineEvents, map_engine_error};
use crate::secrets::{SecretRegistry, redact_rpc_error, redact_task_item};
use crate::terminal::TerminalService;
use crate::workspace_detect::{DetectError, detect_single_repo, detect_workspace};
use crate::{
    chat_rpc, diagnostics_rpc, feature_rpc, project_knowledge_rpc, project_rpc, repo_git_rpc,
    repo_view_rpc, settings_rpc, team_rpc, terminal_rpc, workflow_rpc, worktrees_rpc,
};

/// Used when serializing a response fails, so the client still gets valid JSON.
const SERIALIZE_FALLBACK: &str = r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"failed to serialize response"}}"#;

/// Facts about the running daemon that `system.info` reports.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
}

/// Shared state passed to RPC handlers.
#[derive(Debug, Clone)]
pub struct RpcContext {
    pub info: ServerInfo,
    pub store: store::Store,
    pub events: EventBus,
    pub secrets: SecretRegistry,
    pub providers: agents::ProviderRegistry,
    pub git_config: git::GitConfig,
    pub chats: ChatService,
    pub engine: engine::EngineHandle,
    pub terminals: std::sync::Arc<TerminalService>,
    pub energy: std::sync::Arc<EnergySupervisor>,
    pub clients: crate::idle::ClientCounter,
}

impl RpcContext {
    /// Builds an [`RpcContext`] wiring `ChatService` and `EngineHandle` over the
    /// shared store, event bus, secret registry, provider registry and git config.
    pub fn new(
        info: ServerInfo,
        store: store::Store,
        events: EventBus,
        secrets: SecretRegistry,
        providers: agents::ProviderRegistry,
        git_config: git::GitConfig,
    ) -> Self {
        Self::with_process_ledger(info, store, events, secrets, providers, git_config, None)
    }

    /// Like [`Self::new`], and the engine stops the process groups recorded in
    /// `process_ledger` that a previous `kernd` left alive.
    pub fn with_process_ledger(
        info: ServerInfo,
        store: store::Store,
        events: EventBus,
        secrets: SecretRegistry,
        providers: agents::ProviderRegistry,
        git_config: git::GitConfig,
        process_ledger: Option<agents::ProcessLedger>,
    ) -> Self {
        let chats = ChatService::new(
            store.clone(),
            events.clone(),
            secrets.clone(),
            providers.clone(),
            git_config.clone(),
            info.data_dir.clone(),
        );
        let terminals = TerminalService::new(secrets.redactor());
        let energy = EnergySupervisor::system(std::process::id());
        let mut engine_cfg =
            engine::EngineConfig::new(store.clone(), providers.clone(), git_config.clone());
        let (solo_tx, mut solo_rx) = tokio::sync::mpsc::unbounded_channel();
        engine_cfg.events = std::sync::Arc::new(
            BusEngineEvents::new(
                events.clone(),
                secrets.clone(),
                std::sync::Arc::clone(&energy),
            )
            .with_solo_tasks(solo_tx),
        );
        engine_cfg.redactor = secrets.redactor();
        engine_cfg.agent_turns = energy.clone();
        engine_cfg.data_dir = info.data_dir.clone();
        engine_cfg.process_ledger = process_ledger;
        engine_cfg.kern_runner = engine::ProductionKernStepRunner::new(
            store.clone(),
            info.data_dir.clone(),
            secrets.redactor(),
        );
        engine_cfg.qa_runner = engine::PlaywrightQaRunner::new(store.clone(), secrets.redactor());
        let engine = engine::EngineHandle::new(engine_cfg);
        let chats = chats.with_engine(engine.clone());
        // A plan that came out as one task goes back to its chat to be done there.
        let solo_chats = chats.clone();
        tokio::spawn(async move {
            while let Some((chat_id, task)) = solo_rx.recv().await {
                solo_chats.hand_solo_task(&chat_id, task).await;
            }
        });

        Self {
            info,
            store,
            events,
            secrets,
            providers,
            git_config,
            chats,
            engine,
            terminals,
            energy,
            clients: crate::idle::ClientCounter::default(),
        }
    }

    /// Stops the features with their services, PTY children and the sleep-assertion
    /// process, waiting for each PID.
    pub async fn shutdown_children(&self) {
        self.engine.shutdown().await;
        self.terminals.shutdown().await;
        self.energy.shutdown();
    }
}

/// What the socket loop must do with a handled frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Send this text.
    Reply(String),
    /// Send nothing (client notifications are never answered).
    Silent,
    /// Send this text, then close the socket.
    ReplyAndClose(String),
}

/// State of one connection: the handshake and the subscribed topics.
#[derive(Debug, Default)]
pub struct Connection {
    handshaken: bool,
    topics: BTreeSet<Topic>,
}

/// The outcome of dispatching one request.
enum Dispatched {
    Ok(Value),
    Err(RpcError),
    /// Error after which the connection must close.
    Fatal(RpcError),
}

impl From<RpcError> for Dispatched {
    fn from(error: RpcError) -> Self {
        Dispatched::Err(error)
    }
}

fn to_text<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| SERIALIZE_FALLBACK.to_owned())
}

fn error_text(id: Option<RequestId>, error: RpcError, secrets: &SecretRegistry) -> String {
    let safe_error = redact_rpc_error(error, secrets);
    to_text(&ErrorResponse::new(id, safe_error))
}

/// Absent params count as `null`; a wrong shape is `-32602`. Positional
/// (array) params are never accepted: every method takes named params.
pub(crate) fn parse_params<P: DeserializeOwned>(params: Option<Value>) -> Result<P, RpcError> {
    let params = params.unwrap_or(Value::Null);
    if params.is_array() {
        return Err(RpcError::invalid_params("params must be an object"));
    }
    serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid params: {err}")))
}

pub(crate) fn to_value<T: Serialize>(value: &T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|_| RpcError::internal_error("failed to serialize response"))
}

pub(crate) fn map_store_error(err: store::StoreError, secrets: &SecretRegistry) -> RpcError {
    match err {
        store::StoreError::NotFound(msg) => RpcError::not_found(secrets.redact(&msg)),
        store::StoreError::AlreadyExists(msg) => RpcError::already_exists(secrets.redact(&msg)),
        store::StoreError::InvalidState(msg) => RpcError::invalid_state(secrets.redact(&msg)),
        store::StoreError::BriefVersionStale(msg) => {
            RpcError::brief_version_stale(secrets.redact(&msg))
        }
        store::StoreError::InvalidData(msg) | store::StoreError::InvalidToml(msg) => {
            RpcError::invalid_params(secrets.redact(&msg))
        }
        other => RpcError::internal_error(secrets.redact(&other.to_string())),
    }
}

fn feature_status_from_core(status: kern_core::FeatureStatus) -> FeatureStatus {
    match status {
        kern_core::FeatureStatus::Running => FeatureStatus::Running,
        kern_core::FeatureStatus::WaitingForUser => FeatureStatus::WaitingForUser,
        kern_core::FeatureStatus::Paused => FeatureStatus::Paused,
        kern_core::FeatureStatus::Blocked => FeatureStatus::Blocked,
        kern_core::FeatureStatus::Interrupted => FeatureStatus::Interrupted,
        kern_core::FeatureStatus::Completed => FeatureStatus::Completed,
        kern_core::FeatureStatus::Failed => FeatureStatus::Failed,
        kern_core::FeatureStatus::Cancelled => FeatureStatus::Cancelled,
    }
}

fn task_kind_from_core(kind: kern_core::HumanTaskKind) -> HumanTaskKind {
    match kind {
        kern_core::HumanTaskKind::Question => HumanTaskKind::Question,
        kern_core::HumanTaskKind::Approval => HumanTaskKind::Approval,
        kern_core::HumanTaskKind::Permission => HumanTaskKind::Permission,
        kern_core::HumanTaskKind::MissingSetup => HumanTaskKind::MissingSetup,
        kern_core::HumanTaskKind::ManualVerification => HumanTaskKind::ManualVerification,
        kern_core::HumanTaskKind::DeliveryApproval => HumanTaskKind::DeliveryApproval,
        kern_core::HumanTaskKind::TechnicalBlock => HumanTaskKind::TechnicalBlock,
    }
}

fn task_status_from_core(status: kern_core::HumanTaskStatus) -> HumanTaskStatus {
    match status {
        kern_core::HumanTaskStatus::Pending => HumanTaskStatus::Pending,
        kern_core::HumanTaskStatus::Resolved => HumanTaskStatus::Resolved,
        kern_core::HumanTaskStatus::Cancelled => HumanTaskStatus::Cancelled,
    }
}

pub fn task_item_from_store(record: store::HumanTaskRecord) -> HumanTaskItem {
    HumanTaskItem {
        id: record.id,
        feature_id: record.feature_id,
        step: record.step,
        kind: task_kind_from_core(record.kind),
        title: record.title,
        instructions_md: record.instructions_md,
        options: record
            .options
            .into_iter()
            .map(|o| HumanTaskOption {
                id: o.id,
                label: o.label,
                description: o.description,
            })
            .collect(),
        expected_response: record.expected_response,
        status: task_status_from_core(record.status),
        response: record.response.map(|r| HumanTaskResponse {
            selected_option: r.selected_option,
            text: r.text,
            data: r.data,
        }),
        created_at: record.created_at,
        resolved_at: record.resolved_at,
    }
}

/// Creates a Human Task in `store` with redaction and publishes `task.created`
/// on `system` and `feature:<id>`.
pub async fn create_human_task_and_notify(
    ctx: &RpcContext,
    input: store::NewHumanTask,
) -> Result<store::CreateHumanTaskReceipt, store::StoreError> {
    let redactor = ctx.secrets.redactor();
    let receipt = ctx.store.create_human_task(input, Some(&redactor)).await?;
    let safe_task = redact_task_item(task_item_from_store(receipt.task.clone()), &ctx.secrets);
    ctx.events.publish_task_created(safe_task);
    ctx.events.publish_activity_changed();
    Ok(receipt)
}

fn map_detect_error(err: DetectError) -> RpcError {
    match err {
        DetectError::InvalidPath(path) => RpcError::invalid_path(format!(
            "path does not exist or is not a directory: {}",
            path.display()
        )),
        DetectError::Io { .. } => RpcError::internal_error(err.to_string()),
    }
}

fn stack_to_store(stack: RepoStack) -> store::RepoStack {
    match stack {
        RepoStack::Node => store::RepoStack::Node,
        RepoStack::Rust => store::RepoStack::Rust,
        RepoStack::Python => store::RepoStack::Python,
        RepoStack::Go => store::RepoStack::Go,
        RepoStack::Expo => store::RepoStack::Expo,
        RepoStack::Other => store::RepoStack::Other,
    }
}

fn stack_from_store(stack: store::RepoStack) -> RepoStack {
    match stack {
        store::RepoStack::Node => RepoStack::Node,
        store::RepoStack::Rust => RepoStack::Rust,
        store::RepoStack::Python => RepoStack::Python,
        store::RepoStack::Go => RepoStack::Go,
        store::RepoStack::Expo => RepoStack::Expo,
        store::RepoStack::Other => RepoStack::Other,
    }
}

fn pm_to_store(pm: PackageManager) -> store::PackageManager {
    match pm {
        PackageManager::Pnpm => store::PackageManager::Pnpm,
        PackageManager::Npm => store::PackageManager::Npm,
        PackageManager::Yarn => store::PackageManager::Yarn,
        PackageManager::Bun => store::PackageManager::Bun,
        PackageManager::Cargo => store::PackageManager::Cargo,
        PackageManager::Uv => store::PackageManager::Uv,
        PackageManager::Poetry => store::PackageManager::Poetry,
        PackageManager::Pipenv => store::PackageManager::Pipenv,
        PackageManager::Pip => store::PackageManager::Pip,
        PackageManager::Go => store::PackageManager::Go,
    }
}

fn pm_from_store(pm: store::PackageManager) -> PackageManager {
    match pm {
        store::PackageManager::Pnpm => PackageManager::Pnpm,
        store::PackageManager::Npm => PackageManager::Npm,
        store::PackageManager::Yarn => PackageManager::Yarn,
        store::PackageManager::Bun => PackageManager::Bun,
        store::PackageManager::Cargo => PackageManager::Cargo,
        store::PackageManager::Uv => PackageManager::Uv,
        store::PackageManager::Poetry => PackageManager::Poetry,
        store::PackageManager::Pipenv => PackageManager::Pipenv,
        store::PackageManager::Pip => PackageManager::Pip,
        store::PackageManager::Go => PackageManager::Go,
    }
}

fn commands_to_store(commands: RepoCommands) -> store::RepoCommands {
    store::RepoCommands {
        install: commands.install,
        lint: commands.lint,
        typecheck: commands.typecheck,
        test: commands.test,
        build: commands.build,
        start: commands.start,
        e2e: commands.e2e,
    }
}

fn commands_from_store(commands: store::RepoCommands) -> RepoCommands {
    RepoCommands {
        install: commands.install,
        lint: commands.lint,
        typecheck: commands.typecheck,
        test: commands.test,
        build: commands.build,
        start: commands.start,
        e2e: commands.e2e,
    }
}

fn repo_input_to_store(input: RepositoryInput) -> store::NewRepository {
    store::NewRepository {
        name: input.name,
        path: input.path,
        stack: stack_to_store(input.stack),
        package_manager: input.package_manager.map(pm_to_store),
        commands: commands_to_store(input.commands),
        port: input.port,
        env_files: input.env_files,
    }
}

fn detected_to_store(repo: DetectedRepository) -> store::NewRepository {
    store::NewRepository {
        name: repo.name,
        path: repo.path,
        stack: stack_to_store(repo.stack),
        package_manager: repo.package_manager.map(pm_to_store),
        commands: commands_to_store(repo.commands),
        port: repo.port,
        env_files: repo.env_files,
    }
}

fn repo_update_to_store(update: RepositoryUpdate) -> store::UpdateRepository {
    store::UpdateRepository {
        id: update.id,
        name: update.name,
        stack: update.stack.map(stack_to_store),
        package_manager: update.package_manager.map(pm_to_store),
        commands: update.commands.map(commands_to_store),
        port: update.port,
        env_files: update.env_files,
    }
}

/// Detects the stack of a folder and adds it as a repository of the workspace.
pub(crate) async fn repo_add(
    params: RepoAddParams,
    ctx: &RpcContext,
) -> Result<RepositoryConfig, RpcError> {
    let path = PathBuf::from(&params.path);
    let detected = tokio::task::spawn_blocking(move || detect_single_repo(&path))
        .await
        .map_err(|err| RpcError::internal_error(err.to_string()))?
        .map_err(map_detect_error)?;

    let new_repo = store::NewRepository {
        name: params.name.unwrap_or(detected.name),
        path: detected.path,
        stack: stack_to_store(params.stack.unwrap_or(detected.stack)),
        package_manager: params
            .package_manager
            .or(detected.package_manager)
            .map(pm_to_store),
        commands: commands_to_store(params.commands.unwrap_or(detected.commands)),
        port: params.port.or(detected.port),
        env_files: params.env_files.unwrap_or(detected.env_files),
    };

    let added = ctx
        .store
        .add_repository_in(&params.workspace_id, params.project_id.as_deref(), new_repo)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    ctx.secrets
        .load_repo_env_files(std::path::Path::new(&added.path), &added.env_files)
        .await;
    Ok(repo_from_store(added))
}

fn repo_from_store(repo: store::Repository) -> RepositoryConfig {
    RepositoryConfig {
        id: repo.id,
        workspace_id: repo.workspace_id,
        name: repo.name,
        path: repo.path,
        stack: stack_from_store(repo.stack),
        package_manager: repo.package_manager.map(pm_from_store),
        commands: commands_from_store(repo.commands),
        port: repo.port,
        env_files: repo.env_files,
        created_at: repo.created_at,
        updated_at: repo.updated_at,
    }
}

fn workspace_summary_from_store(summary: store::WorkspaceSummary) -> WorkspaceSummary {
    WorkspaceSummary {
        id: summary.id,
        name: summary.name,
        root_path: summary.root_path,
        repository_count: summary.repository_count,
        created_at: summary.created_at,
        updated_at: summary.updated_at,
    }
}

fn workspace_detail_from_store(detail: store::WorkspaceWithRepos) -> WorkspaceDetail {
    WorkspaceDetail {
        id: detail.workspace.id,
        name: detail.workspace.name,
        root_path: detail.workspace.root_path,
        repositories: detail
            .repositories
            .into_iter()
            .map(repo_from_store)
            .collect(),
        agent_idle_timeout_seconds: detail.workspace.agent_idle_timeout_seconds,
        created_at: detail.workspace.created_at,
        updated_at: detail.workspace.updated_at,
    }
}

fn provider_auth_from_agents(state: agents::AuthState) -> ProviderAuthState {
    match state {
        agents::AuthState::Authenticated => ProviderAuthState::Authenticated,
        agents::AuthState::Unauthenticated => ProviderAuthState::Unauthenticated,
        agents::AuthState::Unknown => ProviderAuthState::Unknown,
    }
}

fn provider_note_from_agents(note: agents::ProviderStatusNote) -> ProviderStatusNoteInfo {
    match note {
        agents::ProviderStatusNote::BinaryNotFound => ProviderStatusNoteInfo::BinaryNotFound,
        agents::ProviderStatusNote::VersionCheckFailed => {
            ProviderStatusNoteInfo::VersionCheckFailed
        }
        agents::ProviderStatusNote::AuthCheckFailed => ProviderStatusNoteInfo::AuthCheckFailed,
        agents::ProviderStatusNote::AuthCheckTimedOut => ProviderStatusNoteInfo::AuthCheckTimedOut,
    }
}

pub(crate) fn provider_info_from_entry(entry: agents::ProviderEntry) -> ProviderInfo {
    // Deliberately excludes `entry.status.binary_path` and never exposes account data.
    ProviderInfo {
        id: entry.id,
        name: entry.name,
        installed: entry.status.installed,
        version: entry.status.version,
        authenticated: provider_auth_from_agents(entry.status.authenticated),
        status_note: entry.status.status_note.map(provider_note_from_agents),
        capabilities: ProviderCapabilitiesInfo {
            live_session: entry.capabilities.live_session,
            resume: entry.capabilities.resume,
            structured_output: entry.capabilities.structured_output,
            steer: entry.capabilities.steer,
            interrupt: entry.capabilities.interrupt,
            interactive_permissions: entry.capabilities.interactive_permissions,
            token_usage: entry.capabilities.token_usage,
            cost: entry.capabilities.cost,
        },
        models: entry
            .models
            .into_iter()
            .map(|m| ProviderModelInfo {
                id: m.id,
                name: m.name,
                is_default: m.is_default,
                efforts: m.efforts,
            })
            .collect(),
        checked_at: entry.checked_at,
    }
}

impl Connection {
    /// Returns true if this connection has completed handshake and is subscribed
    /// to at least one of `topics` (deduplicating multi-topic deliveries).
    pub fn should_receive(&self, topics: &[Topic]) -> bool {
        self.handshaken && topics.iter().any(|topic| self.topics.contains(topic))
    }

    /// Handle one text frame.
    pub async fn handle_text(&mut self, text: &str, ctx: &RpcContext) -> Outcome {
        match classify(text) {
            Incoming::Invalid(mut response) => {
                response.error = redact_rpc_error(response.error, &ctx.secrets);
                Outcome::Reply(to_text(&response))
            }
            Incoming::Notification { .. } => Outcome::Silent,
            Incoming::Request { id, method, params } => {
                match self.dispatch(&method, params, ctx).await {
                    Dispatched::Ok(result) => {
                        Outcome::Reply(to_text(&SuccessResponse::new(id, result)))
                    }
                    Dispatched::Err(error) => {
                        Outcome::Reply(error_text(Some(id), error, &ctx.secrets))
                    }
                    Dispatched::Fatal(error) => {
                        Outcome::ReplyAndClose(error_text(Some(id), error, &ctx.secrets))
                    }
                }
            }
        }
    }

    /// Handle a binary frame: only text JSON is supported.
    pub fn handle_binary(&mut self) -> Outcome {
        Outcome::Reply(to_text(&ErrorResponse::parse_error_binary()))
    }

    async fn dispatch(
        &mut self,
        method: &str,
        params: Option<Value>,
        ctx: &RpcContext,
    ) -> Dispatched {
        if method != methods::HANDSHAKE && !self.handshaken {
            return RpcError::handshake_required().into();
        }
        match self.run(method, params, ctx).await {
            Ok(dispatched) => dispatched,
            Err(error) => Dispatched::Err(error),
        }
    }

    async fn run(
        &mut self,
        method: &str,
        params: Option<Value>,
        ctx: &RpcContext,
    ) -> Result<Dispatched, RpcError> {
        let result = match method {
            methods::HANDSHAKE => {
                if self.handshaken {
                    return Err(RpcError::handshake_already_completed());
                }
                let params: HandshakeParams = parse_params(params)?;
                if params.protocol_version != PROTOCOL_VERSION {
                    return Ok(Dispatched::Fatal(RpcError::protocol_version_mismatch(
                        params.protocol_version,
                    )));
                }
                self.handshaken = true;
                to_value(&HandshakeResult {
                    protocol_version: PROTOCOL_VERSION,
                    server_version: VERSION.to_owned(),
                })?
            }
            methods::PING => {
                parse_params::<<Ping as Method>::Params>(params)?;
                to_value(&Pong::Pong)?
            }
            methods::SYSTEM_INFO => {
                parse_params::<<methods::SystemInfo as Method>::Params>(params)?;
                to_value(&SystemInfoResult {
                    version: VERSION.to_owned(),
                    protocol_version: PROTOCOL_VERSION,
                    data_dir: ctx.info.data_dir.to_string_lossy().into_owned(),
                    logs_dir: ctx.info.logs_dir.to_string_lossy().into_owned(),
                })?
            }
            methods::SUBSCRIBE => {
                let params: SubscriptionParams = parse_params(params)?;
                self.topics.insert(params.topic);
                to_value(&self.subscriptions())?
            }
            methods::UNSUBSCRIBE => {
                let params: SubscriptionParams = parse_params(params)?;
                self.topics.remove(&params.topic);
                to_value(&self.subscriptions())?
            }
            methods::WORKSPACE_DETECT => {
                let params: WorkspaceDetectParams = parse_params(params)?;
                let root = PathBuf::from(params.root_path);
                let (abs_root, repositories) =
                    tokio::task::spawn_blocking(move || detect_workspace(&root))
                        .await
                        .map_err(|err| RpcError::internal_error(err.to_string()))?
                        .map_err(map_detect_error)?;
                to_value(&WorkspaceDetectResult {
                    root_path: abs_root.to_string_lossy().into_owned(),
                    repositories,
                })?
            }
            methods::WORKSPACE_CREATE => {
                let params: WorkspaceCreateParams = parse_params(params)?;
                let (root_path, repositories) = match (params.repositories, params.root_path) {
                    (Some(repos), root_path) => (
                        root_path,
                        repos.into_iter().map(repo_input_to_store).collect(),
                    ),
                    (None, Some(root_str)) => {
                        let root = PathBuf::from(root_str);
                        let (abs_root, detected) =
                            tokio::task::spawn_blocking(move || detect_workspace(&root))
                                .await
                                .map_err(|err| RpcError::internal_error(err.to_string()))?
                                .map_err(map_detect_error)?;
                        (
                            Some(abs_root.to_string_lossy().into_owned()),
                            detected.into_iter().map(detected_to_store).collect(),
                        )
                    }
                    (None, None) => (None, Vec::new()),
                };

                let created = ctx
                    .store
                    .create_workspace(store::NewWorkspace {
                        name: params.name,
                        root_path,
                        repositories,
                    })
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                for repo in &created.repositories {
                    ctx.secrets
                        .load_repo_env_files(std::path::Path::new(&repo.path), &repo.env_files)
                        .await;
                }
                to_value(&workspace_detail_from_store(created))?
            }
            methods::WORKSPACE_LIST => {
                parse_params::<<methods::WorkspaceList as Method>::Params>(params)?;
                let workspaces = ctx
                    .store
                    .list_workspaces()
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?
                    .into_iter()
                    .map(workspace_summary_from_store)
                    .collect();
                to_value(&WorkspaceListResult { workspaces })?
            }
            methods::WORKSPACE_GET => {
                let params: WorkspaceGetParams = parse_params(params)?;
                let detail = ctx
                    .store
                    .get_workspace(&params.id)
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                to_value(&workspace_detail_from_store(detail))?
            }
            methods::WORKSPACE_UPDATE => {
                let params: WorkspaceUpdateParams = parse_params(params)?;
                let updated = ctx
                    .store
                    .update_workspace(
                        &params.id,
                        store::UpdateWorkspace {
                            name: params.name,
                            root_path: params.root_path,
                            agent_idle_timeout_seconds: params.agent_idle_timeout_seconds,
                            repositories: params
                                .repositories
                                .map(|repos| repos.into_iter().map(repo_update_to_store).collect()),
                        },
                    )
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                for repo in &updated.repositories {
                    ctx.secrets
                        .load_repo_env_files(std::path::Path::new(&repo.path), &repo.env_files)
                        .await;
                }
                to_value(&workspace_detail_from_store(updated))?
            }
            methods::REPO_ADD => {
                let params: RepoAddParams = parse_params(params)?;
                to_value(&repo_add(params, ctx).await?)?
            }
            methods::REPO_CLONE => repo_git_rpc::handle_clone(params, ctx).await?,
            methods::REPO_BRANCHES => repo_git_rpc::handle_branches(params, ctx).await?,
            methods::REPO_SWITCH_BRANCH => repo_git_rpc::handle_switch_branch(params, ctx).await?,
            methods::REPO_REMOVE => {
                let params: RepoRemoveParams = parse_params(params)?;
                ctx.store
                    .remove_repository(&params.workspace_id, &params.repo_id)
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                to_value(&RepoRemoveResult {
                    workspace_id: params.workspace_id,
                    repo_id: params.repo_id,
                    removed: true,
                })?
            }
            methods::INBOX_LIST => {
                let params: InboxListParams = parse_params(params)?;
                let tasks = ctx
                    .store
                    .list_inbox(store::InboxFilter {
                        workspace_id: params.workspace_id,
                        feature_id: params.feature_id,
                    })
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?
                    .into_iter()
                    .map(|record| redact_task_item(task_item_from_store(record), &ctx.secrets))
                    .collect();
                to_value(&InboxListResult { tasks })?
            }
            methods::TASK_GET => {
                let params: TaskGetParams = parse_params(params)?;
                let task = ctx
                    .store
                    .get_human_task(&params.id)
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                to_value(&redact_task_item(task_item_from_store(task), &ctx.secrets))?
            }
            methods::TASK_RESPOND => {
                let params: TaskRespondParams = parse_params(params)?;
                let existing = ctx
                    .store
                    .get_human_task(&params.id)
                    .await
                    .map_err(|err| map_store_error(err, &ctx.secrets))?;
                let legacy_manual_key = format!("manual:{}:", existing.step);
                let legacy_manual = existing
                    .logical_key
                    .as_deref()
                    .and_then(|key| key.strip_prefix(&legacy_manual_key))
                    .is_some_and(|cycle| cycle.parse::<u32>().is_ok_and(|cycle| cycle > 0));
                if existing.kind == kern_core::HumanTaskKind::ManualVerification && !legacy_manual {
                    let revision = existing
                        .logical_key
                        .as_deref()
                        .and_then(|key| key.strip_prefix("manual:"))
                        .and_then(|raw| raw.parse::<u32>().ok())
                        .ok_or_else(|| {
                            RpcError::invalid_state("la tarea manual no tiene revisión")
                        })?;
                    let option = params.selected_option.as_deref().unwrap_or("");
                    let text = params.text.clone().unwrap_or_default();
                    let detail = match option {
                        "confirm" => ctx
                            .engine
                            .confirm_manual(&existing.feature_id, revision)
                            .await
                            .map_err(|err| map_engine_error(err, &ctx.secrets))?,
                        "waive" => ctx
                            .engine
                            .complete_as_is(&existing.feature_id, revision, &text)
                            .await
                            .map_err(|err| map_engine_error(err, &ctx.secrets))?,
                        "reject" => {
                            let data_criterion = params
                                .data
                                .as_ref()
                                .and_then(|d| d.get("criterionId"))
                                .and_then(Value::as_str);
                            let data_reason = params
                                .data
                                .as_ref()
                                .and_then(|d| d.get("reason"))
                                .and_then(Value::as_str);
                            let (criterion_id, reason) = match (data_criterion, data_reason) {
                                (Some(cid), Some(r)) => (cid, r),
                                (Some(cid), None) => (cid, text.as_str()),
                                _ => text.split_once(':').unwrap_or((text.as_str(), "rechazado")),
                            };
                            ctx.engine
                                .reject_criterion(
                                    &existing.feature_id,
                                    revision,
                                    criterion_id.trim(),
                                    reason.trim(),
                                )
                                .await
                                .map_err(|err| map_engine_error(err, &ctx.secrets))?
                        }
                        "change" => {
                            let repo_id = params
                                .data
                                .as_ref()
                                .and_then(|d| d.get("repoId"))
                                .and_then(Value::as_str);
                            ctx.engine
                                .request_change(&existing.feature_id, revision, &text, repo_id)
                                .await
                                .map_err(|err| map_engine_error(err, &ctx.secrets))?
                        }
                        _ => {
                            return Err(RpcError::invalid_state(
                                "la verificación manual exige confirm, reject, change o waive",
                            ));
                        }
                    };
                    let task = ctx
                        .store
                        .get_human_task(&params.id)
                        .await
                        .map_err(|err| map_store_error(err, &ctx.secrets))?;
                    let remaining_pending_tasks = ctx
                        .store
                        .count_pending_human_tasks(&existing.feature_id)
                        .await
                        .map_err(|err| map_store_error(err, &ctx.secrets))?;
                    let task_item = redact_task_item(task_item_from_store(task), &ctx.secrets);
                    ctx.events.publish_activity_changed();
                    to_value(&TaskRespondResult {
                        task: task_item,
                        feature_status: detail.status,
                        remaining_pending_tasks,
                    })?
                } else if existing.step == "brief"
                    && existing.status == kern_core::HumanTaskStatus::Pending
                    && params.selected_option.as_deref() == Some("start")
                    && existing.options.iter().any(|option| option.id == "start")
                {
                    // Starting answers the question, in the same transaction.
                    let detail = ctx
                        .engine
                        .start_feature(&existing.feature_id)
                        .await
                        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
                    let task = ctx
                        .store
                        .get_human_task(&params.id)
                        .await
                        .map_err(|err| map_store_error(err, &ctx.secrets))?;
                    let remaining_pending_tasks = ctx
                        .store
                        .count_pending_human_tasks(&existing.feature_id)
                        .await
                        .map_err(|err| map_store_error(err, &ctx.secrets))?;
                    let task_item = redact_task_item(task_item_from_store(task), &ctx.secrets);
                    ctx.events.publish_activity_changed();
                    to_value(&TaskRespondResult {
                        task: task_item,
                        feature_status: detail.status,
                        remaining_pending_tasks,
                    })?
                } else {
                    let redactor = ctx.secrets.redactor();
                    let receipt = ctx
                        .store
                        .respond_human_task(
                            &params.id,
                            kern_core::HumanTaskResponse {
                                selected_option: params.selected_option,
                                text: params.text,
                                data: params.data,
                            },
                            Some(&redactor),
                        )
                        .await
                        .map_err(|err| map_store_error(err, &ctx.secrets))?;
                    let task_item =
                        redact_task_item(task_item_from_store(receipt.task), &ctx.secrets);
                    let feature_status = feature_status_from_core(receipt.feature_status);
                    ctx.events.publish_task_resolved(
                        task_item.clone(),
                        feature_status,
                        receipt.remaining_pending_tasks,
                    );
                    ctx.events.publish_activity_changed();
                    ctx.engine
                        .notify_task_resolved(&task_item.feature_id, &task_item.id);
                    to_value(&TaskRespondResult {
                        task: task_item,
                        feature_status,
                        remaining_pending_tasks: receipt.remaining_pending_tasks,
                    })?
                }
            }
            methods::PROVIDERS_LIST => {
                parse_params::<<methods::ProvidersList as Method>::Params>(params)?;
                let snapshot = ctx.providers.list().await;
                let providers = snapshot
                    .providers
                    .into_iter()
                    .map(provider_info_from_entry)
                    .collect();
                to_value(&ProvidersListResult {
                    providers,
                    cached: snapshot.cached,
                    checked_at: snapshot.checked_at,
                    expires_at: snapshot.expires_at,
                })?
            }
            methods::PROVIDERS_REFRESH => {
                parse_params::<<methods::ProvidersRefresh as Method>::Params>(params)?;
                let snapshot = ctx.providers.refresh().await;
                let providers: Vec<ProviderInfo> = snapshot
                    .providers
                    .into_iter()
                    .map(provider_info_from_entry)
                    .collect();
                if snapshot.changed {
                    ctx.events
                        .publish_providers_changed(providers.clone(), snapshot.checked_at.clone());
                }
                to_value(&ProvidersRefreshResult {
                    providers,
                    changed: snapshot.changed,
                    checked_at: snapshot.checked_at,
                    expires_at: snapshot.expires_at,
                })?
            }
            methods::PROJECT_CREATE => project_rpc::handle_create(params, ctx).await?,
            methods::PROJECT_LIST => project_rpc::handle_list(params, ctx).await?,
            methods::PROJECT_UPDATE => project_rpc::handle_update(params, ctx).await?,
            methods::PROJECT_DELETE => project_rpc::handle_delete(params, ctx).await?,
            methods::PROJECT_KNOWLEDGE => project_knowledge_rpc::handle_get(params, ctx).await?,
            methods::PROJECT_CONTEXT_SET => {
                project_knowledge_rpc::handle_context_set(params, ctx).await?
            }
            methods::PROJECT_NOTE_SAVE => {
                project_knowledge_rpc::handle_note_save(params, ctx).await?
            }
            methods::PROJECT_NOTE_DELETE => {
                project_knowledge_rpc::handle_note_delete(params, ctx).await?
            }
            methods::PROJECT_MEMORY_ADD => {
                project_knowledge_rpc::handle_memory_add(params, ctx).await?
            }
            methods::PROJECT_MEMORY_DECIDE => {
                project_knowledge_rpc::handle_memory_decide(params, ctx).await?
            }
            methods::PROJECT_AGENT_RULES_GET => {
                team_rpc::handle_project_rules_get(params, ctx).await?
            }
            methods::PROJECT_AGENT_RULES_SET => {
                team_rpc::handle_project_rules_set(params, ctx).await?
            }
            methods::TEAM_LIST => team_rpc::handle_list(params, ctx).await?,
            methods::TEAM_SAVE_AGENT => team_rpc::handle_save_agent(params, ctx).await?,
            methods::TEAM_DELETE_AGENT => team_rpc::handle_delete_agent(params, ctx).await?,
            methods::THREAD_CREATE => project_rpc::handle_thread_create(params, ctx).await?,
            methods::THREAD_DELETE => project_rpc::handle_thread_delete(params, ctx).await?,
            methods::THREAD_LIST => project_rpc::handle_thread_list(params, ctx).await?,
            methods::THREAD_BOARD => project_rpc::handle_thread_board(params, ctx).await?,
            methods::THREAD_BACKLOG => project_rpc::handle_thread_backlog(params, ctx).await?,
            methods::THREAD_BACKLOG_SAVE => {
                project_rpc::handle_thread_backlog_save(params, ctx).await?
            }
            methods::THREAD_PLAN_CLASSIFY => {
                project_rpc::handle_thread_plan_classify(params, ctx).await?
            }
            methods::THREAD_PLAN_ADVISE => {
                project_rpc::handle_thread_plan_advise(params, ctx).await?
            }
            methods::THREAD_PLAN_RULES => {
                project_rpc::handle_thread_plan_rules(params, ctx).await?
            }
            methods::THREAD_PLAN_AGENT => {
                project_rpc::handle_thread_plan_agent(params, ctx).await?
            }
            methods::THREAD_PLAN_ASSIGN => {
                project_rpc::handle_thread_plan_assign(params, ctx).await?
            }
            methods::THREAD_PLAN_DELIVERY => {
                project_rpc::handle_thread_plan_delivery(params, ctx).await?
            }
            methods::THREAD_PLAN_SAVE_WORKFLOW => {
                project_rpc::handle_thread_plan_save_workflow(params, ctx).await?
            }
            methods::THREAD_WAVES => project_rpc::handle_thread_waves(params, ctx).await?,
            methods::THREAD_DELIVERY_GET => {
                project_rpc::handle_thread_delivery_get(params, ctx).await?
            }
            methods::THREAD_DELIVERY_VERIFY => {
                project_rpc::handle_thread_delivery_verify(params, ctx).await?
            }
            methods::THREAD_DELIVERY_APPROVE => {
                project_rpc::handle_thread_delivery_approve(params, ctx).await?
            }
            methods::THREAD_DELIVERY_REJECT => {
                project_rpc::handle_thread_delivery_reject(params, ctx).await?
            }
            methods::THREAD_BACKLOG_MESSAGE => {
                project_rpc::handle_thread_backlog_message(params, ctx).await?
            }
            methods::THREAD_BACKLOG_VERSIONS => {
                project_rpc::handle_thread_backlog_versions(params, ctx).await?
            }
            methods::THREAD_BACKLOG_APPROVE => {
                project_rpc::handle_thread_backlog_approve(params, ctx).await?
            }
            methods::THREAD_MOVE => project_rpc::handle_thread_move(params, ctx).await?,
            methods::THREAD_CREATE_TASK => {
                project_rpc::handle_thread_create_task(params, ctx).await?
            }
            methods::CHAT_CREATE => chat_rpc::handle_create(params, ctx).await?,
            methods::CHAT_SEND => chat_rpc::handle_send(params, ctx).await?,
            methods::CHAT_STEER => chat_rpc::handle_steer(params, ctx).await?,
            methods::CHAT_INTERRUPT => chat_rpc::handle_interrupt(params, ctx).await?,
            methods::CHAT_RESPOND => chat_rpc::handle_respond(params, ctx).await?,
            methods::CHAT_LIST => chat_rpc::handle_list(params, ctx).await?,
            methods::CHAT_GET => chat_rpc::handle_get(params, ctx).await?,
            methods::CHAT_ARCHIVE => chat_rpc::handle_archive(params, ctx).await?,
            methods::CHAT_CHANGES => chat_rpc::handle_changes(params, ctx).await?,
            methods::WORKFLOW_TEMPLATES => workflow_rpc::handle_templates(params, ctx).await?,
            methods::WORKFLOW_VALIDATE => workflow_rpc::handle_validate(params, ctx).await?,
            methods::WORKFLOW_SAVE_TEMPLATE => {
                workflow_rpc::handle_save_template(params, ctx).await?
            }
            methods::FEATURE_CREATE => feature_rpc::handle_create(params, ctx).await?,
            methods::FEATURE_APPLY_WORKFLOW => {
                feature_rpc::handle_apply_workflow(params, ctx).await?
            }
            methods::FEATURE_SUGGEST_WORKFLOW => {
                feature_rpc::handle_suggest_workflow(params, ctx).await?
            }
            methods::FEATURE_UPDATE_WORKFLOW_DRAFT => {
                feature_rpc::handle_update_workflow_draft(params, ctx).await?
            }
            methods::BROWSER_INSTALL => feature_rpc::handle_browser_install(params, ctx).await?,
            methods::WORKSPACE_TEST_USERS_SET => {
                feature_rpc::handle_test_users_set(params, ctx).await?
            }
            methods::WORKSPACE_TEST_USERS_LIST => {
                feature_rpc::handle_test_users_list(params, ctx).await?
            }
            methods::WORKSPACE_TEST_USERS_REMOVE => {
                feature_rpc::handle_test_users_remove(params, ctx).await?
            }
            methods::FEATURE_START => feature_rpc::handle_start(params, ctx).await?,
            methods::FEATURE_SET_SIZE => feature_rpc::handle_set_size(params, ctx).await?,
            methods::FEATURE_PAUSE => feature_rpc::handle_pause(params, ctx).await?,
            methods::FEATURE_RESUME => feature_rpc::handle_resume(params, ctx).await?,
            methods::FEATURE_CANCEL => feature_rpc::handle_cancel(params, ctx).await?,
            methods::FEATURE_GET => feature_rpc::handle_get(params, ctx).await?,
            methods::FEATURE_LIST => feature_rpc::handle_list(params, ctx).await?,
            methods::FEATURE_BRIEF => feature_rpc::handle_brief(params, ctx).await?,
            methods::FEATURE_BRIEF_VERSIONS => {
                feature_rpc::handle_brief_versions(params, ctx).await?
            }
            methods::FEATURE_BRIEF_MESSAGE => {
                feature_rpc::handle_brief_message(params, ctx).await?
            }
            methods::FEATURE_BRIEF_APPROVE => {
                feature_rpc::handle_brief_approve(params, ctx).await?
            }
            methods::FEATURE_FINDINGS => feature_rpc::handle_findings(params, ctx).await?,
            methods::FEATURE_REPORT => feature_rpc::handle_report(params, ctx).await?,
            methods::FEATURE_CONFIRM_MANUAL => {
                feature_rpc::handle_confirm_manual(params, ctx).await?
            }
            methods::FEATURE_REJECT_CRITERION => {
                feature_rpc::handle_reject_criterion(params, ctx).await?
            }
            methods::FEATURE_REQUEST_CHANGE => {
                feature_rpc::handle_request_change(params, ctx).await?
            }
            methods::FEATURE_COMPLETE_AS_IS => {
                feature_rpc::handle_complete_as_is(params, ctx).await?
            }
            methods::FEATURE_REOPEN => feature_rpc::handle_reopen(params, ctx).await?,
            methods::TERMINAL_OPEN => terminal_rpc::handle_open(params, ctx).await?,
            methods::TERMINAL_LIST => terminal_rpc::handle_list(params, ctx).await?,
            methods::TERMINAL_READ => terminal_rpc::handle_read(params, ctx).await?,
            methods::TERMINAL_WRITE => terminal_rpc::handle_write(params, ctx).await?,
            methods::TERMINAL_RESIZE => terminal_rpc::handle_resize(params, ctx).await?,
            methods::TERMINAL_CLOSE => terminal_rpc::handle_close(params, ctx).await?,
            methods::GIT_DIFF => repo_view_rpc::handle_diff(params, ctx).await?,
            methods::FILES_TREE => repo_view_rpc::handle_tree(params, ctx).await?,
            methods::FILES_READ => repo_view_rpc::handle_read(params, ctx).await?,
            methods::SYSTEM_ACTIVITY => {
                parse_params::<protocol::methods::EmptyParams>(params)?;
                to_value(&crate::activity::activity_snapshot(ctx).await?)?
            }
            methods::SETTINGS_GET => settings_rpc::handle_get(params, ctx).await?,
            methods::SETTINGS_UPDATE => settings_rpc::handle_update(params, ctx).await?,
            methods::FEATURE_SET_TASK_MODEL => {
                feature_rpc::handle_set_task_model(params, ctx).await?
            }
            methods::FEATURE_PLANNED_TASKS => {
                feature_rpc::handle_planned_tasks(params, ctx).await?
            }
            methods::SETTINGS_QUEUE_LIMITS_GET => {
                settings_rpc::handle_queue_limits_get(params, ctx).await?
            }
            methods::SETTINGS_QUEUE_LIMITS_SET => {
                settings_rpc::handle_queue_limits_set(params, ctx).await?
            }
            methods::WORKTREES_LIST => worktrees_rpc::handle_list(params, ctx).await?,
            methods::WORKTREES_CLEANUP => worktrees_rpc::handle_cleanup(params, ctx).await?,
            methods::DIAGNOSTICS_GET => diagnostics_rpc::handle_get(params, ctx).await?,
            methods::DIAGNOSTICS_EXPORT => diagnostics_rpc::handle_export(params, ctx).await?,
            other => return Err(RpcError::method_not_found(other)),
        };
        Ok(Dispatched::Ok(result))
    }

    fn subscriptions(&self) -> SubscriptionResult {
        SubscriptionResult {
            topics: self.topics.iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn test_ctx() -> (tempfile::TempDir, RpcContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = store::Store::open(&dir.path().join("kern.db"))
            .await
            .unwrap();
        let ctx = RpcContext::new(
            ServerInfo {
                data_dir: PathBuf::from("/data/Application Support/app.kern.desktop"),
                logs_dir: PathBuf::from("/data/Application Support/app.kern.desktop/logs"),
            },
            store,
            EventBus::new(),
            SecretRegistry::new(),
            agents::ProviderRegistry::new(vec![]),
            git::GitConfig::new(dir.path().join("worktrees")),
        );
        (dir, ctx)
    }

    fn reply(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Reply(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("expected Reply, got {other:?}"),
        }
    }

    async fn send(connection: &mut Connection, ctx: &RpcContext, text: &str) -> Value {
        reply(connection.handle_text(text, ctx).await)
    }

    async fn ready(ctx: &RpcContext) -> Connection {
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            ctx,
            &json!({"jsonrpc":"2.0","id":0,"method":"handshake","params":{"protocolVersion":PROTOCOL_VERSION}}).to_string(),
        )
        .await;
        assert_eq!(
            response["result"]["protocolVersion"],
            json!(PROTOCOL_VERSION)
        );
        connection
    }

    #[tokio::test]
    async fn handshake_succeeds_with_the_exact_version() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":"h","method":"handshake","params":{"protocolVersion":1,"client":{"name":"t","version":"1"}}}"#,
        )
        .await;
        assert_eq!(
            response,
            json!({"jsonrpc":"2.0","id":"h","result":{"protocolVersion":1,"serverVersion":VERSION}})
        );
    }

    #[tokio::test]
    async fn requests_before_the_handshake_are_rejected_and_the_connection_stays_open() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = Connection::default();
        for method in [
            "ping",
            "system.info",
            "subscribe",
            "unsubscribe",
            "workspace.list",
            "nope",
        ] {
            let response = send(
                &mut connection,
                &ctx,
                &json!({"jsonrpc":"2.0","id":5,"method":method}).to_string(),
            )
            .await;
            assert_eq!(response["id"], json!(5));
            assert_eq!(response["error"]["code"], json!(-32000), "{method}");
        }
        // Still usable: the handshake works afterwards.
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":1}}"#,
        )
        .await;
        assert!(response.get("result").is_some());
    }

    #[tokio::test]
    async fn wrong_version_replies_with_supported_version_and_closes() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = Connection::default();
        let outcome = connection
            .handle_text(
                r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":99}}"#,
                &ctx,
            )
            .await;
        let Outcome::ReplyAndClose(text) = outcome else {
            panic!("expected ReplyAndClose, got {outcome:?}");
        };
        let response: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(response["error"]["code"], json!(-32001));
        assert_eq!(
            response["error"]["data"],
            json!({"supportedVersion":PROTOCOL_VERSION,"receivedVersion":99})
        );
        assert_eq!(response["id"], json!(1));
    }

    #[tokio::test]
    async fn invalid_handshake_params_do_not_count_as_a_handshake() {
        let (_dir, ctx) = test_ctx().await;
        for params in [
            json!({}),
            json!({"protocolVersion":"1"}),
            json!({"protocolVersion":1.5}),
            json!({"protocolVersion":-1}),
            json!(null),
            json!([1]),
        ] {
            let mut connection = Connection::default();
            let response = send(
                &mut connection,
                &ctx,
                &json!({"jsonrpc":"2.0","id":1,"method":"handshake","params":params}).to_string(),
            )
            .await;
            assert_eq!(response["error"]["code"], json!(-32602), "{params}");
            let response = send(
                &mut connection,
                &ctx,
                r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            )
            .await;
            assert_eq!(response["error"]["code"], json!(-32000));
        }
        let mut connection = Connection::default();
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake"}"#,
        )
        .await;
        assert_eq!(response["error"]["code"], json!(-32602));
    }

    #[tokio::test]
    async fn second_handshake_is_rejected() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":2,"method":"handshake","params":{"protocolVersion":1}}"#,
        )
        .await;
        assert_eq!(response["error"]["code"], json!(-32002));
        // The connection is still usable.
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        )
        .await;
        assert_eq!(response["result"], json!("pong"));
    }

    #[tokio::test]
    async fn ping_accepts_absent_null_and_empty_params() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        for text in [
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":null}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{}}"#,
        ] {
            assert_eq!(
                send(&mut connection, &ctx, text).await,
                json!({"jsonrpc":"2.0","id":1,"result":"pong"}),
                "{text}"
            );
        }
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"a":1}}"#,
        )
        .await;
        assert_eq!(response["error"]["code"], json!(-32602));
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[1]}"#,
        )
        .await;
        assert_eq!(response["error"]["code"], json!(-32602));
    }

    #[tokio::test]
    async fn ids_are_echoed_unchanged() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        for id in [json!(0), json!(""), json!("abc"), json!(42)] {
            let response = send(
                &mut connection,
                &ctx,
                &json!({"jsonrpc":"2.0","id":id,"method":"ping"}).to_string(),
            )
            .await;
            assert_eq!(response["id"], id);
        }
    }

    #[tokio::test]
    async fn system_info_reports_version_and_paths() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"system.info"}"#,
        )
        .await;
        assert_eq!(
            response["result"],
            json!({
                "version": VERSION,
                "protocolVersion": PROTOCOL_VERSION,
                "dataDir": "/data/Application Support/app.kern.desktop",
                "logsDir": "/data/Application Support/app.kern.desktop/logs"
            })
        );
    }

    #[tokio::test]
    async fn unknown_method_after_the_handshake_is_method_not_found() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#,
        )
        .await;
        assert_eq!(response["id"], json!(2));
        assert_eq!(response["error"]["code"], json!(-32601));
        assert_eq!(response["error"]["message"], json!("unknown method: nope"));
        assert!(response.get("result").is_none());
    }

    #[tokio::test]
    async fn client_notifications_are_never_answered() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = Connection::default();
        // Before the handshake, unknown and known methods alike.
        for text in [
            r#"{"jsonrpc":"2.0","method":"nope"}"#,
            r#"{"jsonrpc":"2.0","method":"ping"}"#,
            r#"{"jsonrpc":"2.0","method":"handshake","params":{"protocolVersion":1}}"#,
        ] {
            assert_eq!(connection.handle_text(text, &ctx).await, Outcome::Silent);
        }
        // A notification never performs the handshake.
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )
        .await;
        assert_eq!(response["error"]["code"], json!(-32000));
        let mut connection = ready(&ctx).await;
        assert_eq!(
            connection
                .handle_text(r#"{"jsonrpc":"2.0","method":"ping"}"#, &ctx)
                .await,
            Outcome::Silent
        );
    }

    #[tokio::test]
    async fn malformed_frames_get_standard_errors_and_keep_the_connection() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let cases = [
            ("{not json", Value::Null, -32700),
            ("[]", Value::Null, -32600),
            ("42", Value::Null, -32600),
            (r#"{"id":1,"method":"ping"}"#, json!(1), -32600),
            (r#"{"jsonrpc":"2.0","id":1,"method":5}"#, json!(1), -32600),
            (
                r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
                Value::Null,
                -32600,
            ),
        ];
        for (text, id, code) in cases {
            let response = send(&mut connection, &ctx, text).await;
            assert_eq!(response["id"], id, "{text}");
            assert_eq!(response["error"]["code"], json!(code), "{text}");
            assert_eq!(response["jsonrpc"], json!("2.0"));
        }
        let response = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )
        .await;
        assert_eq!(response["result"], json!("pong"));
    }

    #[test]
    fn binary_frames_are_parse_errors() {
        let mut connection = Connection::default();
        let response = reply(connection.handle_binary());
        assert_eq!(response["id"], Value::Null);
        assert_eq!(response["error"]["code"], json!(-32700));
    }

    #[tokio::test]
    async fn subscribe_and_unsubscribe_are_idempotent() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let cases = [
            ("subscribe", "system", json!({"topics":["system"]})),
            ("subscribe", "system", json!({"topics":["system"]})),
            (
                "subscribe",
                "feature:abc",
                json!({"topics":["system","feature:abc"]}),
            ),
            ("unsubscribe", "system", json!({"topics":["feature:abc"]})),
            ("unsubscribe", "system", json!({"topics":["feature:abc"]})),
            (
                "unsubscribe",
                "feature:never",
                json!({"topics":["feature:abc"]}),
            ),
        ];
        for (method, topic, expected) in cases {
            let response = send(
                &mut connection,
                &ctx,
                &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"topic":topic}})
                    .to_string(),
            )
            .await;
            assert_eq!(response["result"], expected);
        }
    }

    #[tokio::test]
    async fn invalid_topics_and_params_are_invalid_params() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        for method in ["subscribe", "unsubscribe"] {
            for topic in ["", "feature:", "otro"] {
                let response = send(
                    &mut connection,
                    &ctx,
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"topic":topic}})
                        .to_string(),
                )
                .await;
                assert_eq!(
                    response["error"]["code"],
                    json!(-32602),
                    "{method} {topic:?}"
                );
            }
            for params in [json!({}), json!({"topic":1}), json!(null), json!("system")] {
                let response = send(
                    &mut connection,
                    &ctx,
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
                )
                .await;
                assert_eq!(
                    response["error"]["code"],
                    json!(-32602),
                    "{method} {params}"
                );
            }
            let response = send(
                &mut connection,
                &ctx,
                &json!({"jsonrpc":"2.0","id":1,"method":method}).to_string(),
            )
            .await;
            assert_eq!(response["error"]["code"], json!(-32602));
        }
    }

    #[tokio::test]
    async fn replies_never_carry_result_and_error_together() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = Connection::default();
        for text in [
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"handshake","params":{"protocolVersion":1}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            "{",
        ] {
            let response = send(&mut connection, &ctx, text).await;
            assert_ne!(
                response.get("result").is_some(),
                response.get("error").is_some()
            );
        }
    }

    #[tokio::test]
    async fn error_messages_do_not_contain_the_token() {
        // The token never reaches this layer; this guards against a future
        // change that would put request context into error messages.
        let (_dir, ctx) = test_ctx().await;
        let token = "super-secret-token";
        let mut connection = Connection::default();
        let mut outputs = Vec::new();
        for text in ["{", "[]", r#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#] {
            outputs.push(to_text(&reply(connection.handle_text(text, &ctx).await)));
        }
        outputs.push(to_text(&reply(connection.handle_binary())));
        assert!(outputs.iter().all(|text| !text.contains(token)));
    }

    #[tokio::test]
    async fn workspace_rpc_handlers_dispatch_all_seven_methods() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;

        let fixture = tempfile::tempdir().unwrap();
        let web_dir = fixture.path().join("web");
        std::fs::create_dir_all(web_dir.join(".git")).unwrap();
        std::fs::write(web_dir.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(
            web_dir.join("package.json"),
            r#"{"name":"web","scripts":{"dev":"vite","test":"vitest run"},"devDependencies":{"vite":"^6.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(web_dir.join(".env.local"), "IGNORED=secret\n").unwrap();

        let api_dir = fixture.path().join("api");
        std::fs::create_dir_all(api_dir.join(".git")).unwrap();
        std::fs::write(api_dir.join("Cargo.toml"), "[package]\nname = \"api\"\n").unwrap();

        let standalone = tempfile::tempdir().unwrap();
        let go_dir = standalone.path().join("worker");
        std::fs::create_dir_all(go_dir.join(".git")).unwrap();
        std::fs::write(go_dir.join("go.mod"), "module example.com/worker\n").unwrap();

        // 1. workspace.detect previews without persisting.
        let detect = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "workspace.detect",
                "params": { "rootPath": fixture.path().to_string_lossy() }
            })
            .to_string(),
        )
        .await;
        assert_eq!(
            detect["result"]["repositories"].as_array().unwrap().len(),
            2
        );

        let list_empty = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":11,"method":"workspace.list"}"#,
        )
        .await;
        assert_eq!(list_empty["result"]["workspaces"], json!([]));

        // 2. workspace.create auto-detects from rootPath.
        let created = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "workspace.create",
                "params": {
                    "name": "Demo",
                    "rootPath": fixture.path().to_string_lossy()
                }
            })
            .to_string(),
        )
        .await;
        let ws_id = created["result"]["id"].as_str().unwrap().to_owned();
        let web_id = created["result"]["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "web")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();

        // 3. workspace.list
        let list = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":13,"method":"workspace.list"}"#,
        )
        .await;
        assert_eq!(list["result"]["workspaces"][0]["repositoryCount"], json!(2));

        // 4. workspace.get
        let got = send(
            &mut connection,
            &ctx,
            &json!({"jsonrpc":"2.0","id":14,"method":"workspace.get","params":{"id":ws_id}})
                .to_string(),
        )
        .await;
        assert_eq!(got["result"]["name"], json!("Demo"));

        // 5. workspace.update
        let updated = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "workspace.update",
                "params": {
                    "id": ws_id,
                    "name": "Updated Demo",
                    "repositories": [{"id": web_id, "name": "frontend", "port": 4173}]
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(updated["result"]["name"], json!("Updated Demo"));
        let frontend = updated["result"]["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == web_id)
            .unwrap();
        assert_eq!(frontend["name"], json!("frontend"));
        assert_eq!(frontend["port"], json!(4173));

        // 6. repo.add + duplicate (-32004) + invalid path (-32005)
        let added = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "repo.add",
                "params": {"workspaceId": ws_id, "path": go_dir.to_string_lossy()}
            })
            .to_string(),
        )
        .await;
        assert_eq!(added["result"]["stack"], json!("go"));
        let go_id = added["result"]["id"].as_str().unwrap().to_owned();

        let dup = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 17,
                "method": "repo.add",
                "params": {"workspaceId": ws_id, "path": go_dir.to_string_lossy()}
            })
            .to_string(),
        )
        .await;
        assert_eq!(dup["error"]["code"], json!(-32004));

        let invalid = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 18,
                "method": "repo.add",
                "params": {"workspaceId": ws_id, "path": "/definitely/missing/kern-repo"}
            })
            .to_string(),
        )
        .await;
        assert_eq!(invalid["error"]["code"], json!(-32005));

        // 7. repo.remove + missing (-32003)
        let removed = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 19,
                "method": "repo.remove",
                "params": {"workspaceId": ws_id, "repoId": go_id}
            })
            .to_string(),
        )
        .await;
        assert_eq!(removed["result"]["removed"], json!(true));

        let missing = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "repo.remove",
                "params": {"workspaceId": ws_id, "repoId": go_id}
            })
            .to_string(),
        )
        .await;
        assert_eq!(missing["error"]["code"], json!(-32003));
    }

    #[tokio::test]
    async fn human_tasks_rpc_handlers_emit_notifications_and_enforce_state() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let mut rx = ctx.events.subscribe();

        let ws = ctx
            .store
            .create_workspace(store::NewWorkspace {
                name: "RPC Tasks WS".to_owned(),
                root_path: None,
                repositories: vec![],
            })
            .await
            .unwrap()
            .workspace;
        let (feature, _) = ctx
            .store
            .create_running_feature_at(&ws.id, "Feature X", "", "plan", 1_700_000_000_000)
            .await
            .unwrap();

        // Subscribe to both system and feature:<id> to verify Connection::should_receive deduplication.
        let _ = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":1,"method":"subscribe","params":{"topic":"system"}}"#,
        )
        .await;
        let _ = send(
            &mut connection,
            &ctx,
            &json!({"jsonrpc":"2.0","id":2,"method":"subscribe","params":{"topic":format!("feature:{}", feature.id)}})
                .to_string(),
        )
        .await;

        let created = create_human_task_and_notify(
            &ctx,
            store::NewHumanTask {
                feature_id: feature.id.clone(),
                step: "plan".to_owned(),
                kind: kern_core::HumanTaskKind::Approval,
                title: "Approve plan".to_owned(),
                instructions_md: "Review plan".to_owned(),
                options: vec![kern_core::HumanTaskOption {
                    id: "ok".to_owned(),
                    label: "OK".to_owned(),
                    description: None,
                }],
                expected_response: "Select ok".to_owned(),
            },
        )
        .await
        .unwrap();

        let ev_created = rx.recv().await.unwrap();
        assert!(connection.should_receive(&ev_created.topics));
        assert!(matches!(
            ev_created.notification,
            protocol::ServerNotification::TaskCreated(_)
        ));
        // F-14a also asks the menu to reload. That notice follows the task event.
        let ev_activity = rx.recv().await.unwrap();
        assert!(connection.should_receive(&ev_activity.topics));
        assert!(matches!(
            ev_activity.notification,
            protocol::ServerNotification::ActivityChanged(_)
        ));

        let inbox = send(
            &mut connection,
            &ctx,
            r#"{"jsonrpc":"2.0","id":3,"method":"inbox.list"}"#,
        )
        .await;
        assert_eq!(inbox["result"]["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(inbox["result"]["tasks"][0]["id"], json!(created.task.id));

        let fetched = send(
            &mut connection,
            &ctx,
            &json!({"jsonrpc":"2.0","id":4,"method":"task.get","params":{"id":created.task.id}})
                .to_string(),
        )
        .await;
        assert_eq!(fetched["result"]["title"], json!("Approve plan"));

        let resolved = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc":"2.0",
                "id":5,
                "method":"task.respond",
                "params":{"id":created.task.id,"selectedOption":"ok","text":"Approved"}
            })
            .to_string(),
        )
        .await;
        assert_eq!(resolved["result"]["featureStatus"], json!("running"));
        assert_eq!(resolved["result"]["remainingPendingTasks"], json!(0));

        let ev_resolved = rx.recv().await.unwrap();
        assert!(connection.should_receive(&ev_resolved.topics));
        assert!(matches!(
            ev_resolved.notification,
            protocol::ServerNotification::TaskResolved(_)
        ));
        let ev_activity_resolved = rx.recv().await.unwrap();
        assert!(connection.should_receive(&ev_activity_resolved.topics));
        assert!(matches!(
            ev_activity_resolved.notification,
            protocol::ServerNotification::ActivityChanged(_)
        ));

        // Second response fails with InvalidState (-32006).
        let second = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc":"2.0",
                "id":6,
                "method":"task.respond",
                "params":{"id":created.task.id,"selectedOption":"ok"}
            })
            .to_string(),
        )
        .await;
        assert_eq!(second["error"]["code"], json!(-32006));
    }

    #[tokio::test]
    async fn pre_serialization_redaction_preserves_json_rpc_syntax_and_catches_escaped_secrets() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;

        let escaped_secret = ["sec_\"quote\"_", "\\slash\\_999"].concat();
        ctx.secrets.register_dotenv_content(
            "DEBUG=true\n\
             WORKERS=false\n\
             EMPTY=null\n\
             LOG_LEVEL=info\n\
             PORT=3000\n\
             COMPLEX_SECRET=\"sec_\\\"quote\\\"_\\\\slash\\\\_999\"\n",
        );

        // Even if `LOG_LEVEL=info` was registered as a literal, pre-serialization notification
        // redaction preserves `level: "info"` and redacts JSON-escapable secrets in `message`.
        let notif = crate::secrets::redact_notification(
            protocol::ServerNotification::SystemLog(protocol::SystemLogParams {
                level: protocol::LogLevel::Info,
                message: format!("failed with {escaped_secret}"),
                target: "kernd::test".to_owned(),
                timestamp: "2026-12-02T16:38:00.000Z".to_owned(),
            }),
            &ctx.secrets,
        );
        let serialized = serde_json::to_string(&notif.into_envelope().unwrap()).unwrap();
        let parsed: Value = serde_json::from_str(&serialized).unwrap();
        assert_eq!(parsed["params"]["level"], json!("info"));
        assert_eq!(parsed["params"]["message"], json!("failed with [REDACTED]"));
        assert!(!serialized.contains(&escaped_secret));

        // JSON boolean literals (`"removed": true`) in RPC responses are never corrupted.
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().join("app");
        std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
        std::fs::write(repo_dir.join("Cargo.toml"), "[package]\nname = \"app\"\n").unwrap();
        std::fs::write(
            repo_dir.join(".env.example"),
            "LOG_LEVEL=info\nDEBUG=true\n",
        )
        .unwrap();

        let ws = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "workspace.create",
                "params": {
                    "name": "JsonSafe WS",
                    "rootPath": repo_tmp.path().to_string_lossy()
                }
            })
            .to_string(),
        )
        .await;
        let ws_id = ws["result"]["id"].as_str().unwrap().to_owned();
        let repo_id = ws["result"]["repositories"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let removed = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "repo.remove",
                "params": { "workspaceId": ws_id, "repoId": repo_id }
            })
            .to_string(),
        )
        .await;
        assert_eq!(removed["result"]["removed"], json!(true));

        // Secrets containing quotes/backslashes in task responses are redacted before JSON serialization.
        let (feature, _) = ctx
            .store
            .create_running_feature_at(&ws_id, "Escaped test", "", "dev", 1_700_000_000_000)
            .await
            .unwrap();
        let created = create_human_task_and_notify(
            &ctx,
            store::NewHumanTask {
                feature_id: feature.id.clone(),
                step: "dev".to_owned(),
                kind: kern_core::HumanTaskKind::Question,
                title: format!("Question about {escaped_secret}"),
                instructions_md: "Reply".to_owned(),
                options: vec![],
                expected_response: "text".to_owned(),
            },
        )
        .await
        .unwrap();

        let responded = send(
            &mut connection,
            &ctx,
            &json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "task.respond",
                "params": {
                    "id": created.task.id,
                    "text": format!("here is {escaped_secret}"),
                    "data": { "raw": escaped_secret }
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(responded["result"]["featureStatus"], json!("running"));
        assert_eq!(responded["result"]["task"]["status"], json!("resolved"));
        assert_eq!(
            responded["result"]["task"]["title"],
            json!("Question about [REDACTED]")
        );
        assert_eq!(
            responded["result"]["task"]["response"]["text"],
            json!("here is [REDACTED]")
        );
        assert_eq!(
            responded["result"]["task"]["response"]["data"]["raw"],
            json!("[REDACTED]")
        );
    }

    #[tokio::test]
    async fn ac_5_queue_limits_go_through_the_api_with_their_bounds() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let call = |id: u64, method: &str, params: Value| {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string()
        };

        let read = send(
            &mut connection,
            &ctx,
            &call(1, "settings.queue_limits.get", json!({})),
        )
        .await;
        assert_eq!(read["result"]["customized"], json!(false));
        assert_eq!(read["result"]["max"], json!({"agents": 8, "heavy": 4}));

        let set = send(
            &mut connection,
            &ctx,
            &call(
                2,
                "settings.queue_limits.set",
                json!({"agents": 3, "heavy": 2}),
            ),
        )
        .await;
        assert_eq!(set["result"]["current"], json!({"agents": 3, "heavy": 2}));
        assert_eq!(set["result"]["customized"], json!(true));

        let bad = send(
            &mut connection,
            &ctx,
            &call(3, "settings.queue_limits.set", json!({"agents": 9})),
        )
        .await;
        assert_eq!(bad["error"]["code"], json!(-32602));

        let reset = send(
            &mut connection,
            &ctx,
            &call(4, "settings.queue_limits.set", json!({"reset": true})),
        )
        .await;
        assert_eq!(reset["result"]["customized"], json!(false));
        assert_eq!(reset["result"]["current"], reset["result"]["recommended"]);
    }

    #[tokio::test]
    async fn ac_2_task_model_requests_reject_what_the_engine_rejects() {
        let (_dir, ctx) = test_ctx().await;
        let mut connection = ready(&ctx).await;
        let missing = send(
            &mut connection,
            &ctx,
            &json!({"jsonrpc":"2.0","id":1,"method":"feature.planned_tasks","params":{"featureId":"nope"}})
                .to_string(),
        )
        .await;
        assert!(missing["error"].is_object());
        let alone = send(
            &mut connection,
            &ctx,
            &json!({"jsonrpc":"2.0","id":2,"method":"feature.set_task_model",
                "params":{"featureId":"f","repoId":"r","taskId":"t","model":"m"}})
            .to_string(),
        )
        .await;
        assert_eq!(alone["error"]["code"], json!(-32602));
    }
}
