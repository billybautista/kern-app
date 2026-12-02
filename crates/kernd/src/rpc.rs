//! JSON-RPC dispatch for one WebSocket connection, built on the `protocol`
//! crate. It turns incoming frames into [`Outcome`]s and never touches the socket.

use std::collections::BTreeSet;
use std::path::PathBuf;

use protocol::methods::{self, Method, Ping, Pong};
use protocol::{
    DetectedRepository, ErrorResponse, HandshakeParams, HandshakeResult, Incoming,
    PROTOCOL_VERSION, PackageManager, RepoAddParams, RepoCommands, RepoRemoveParams,
    RepoRemoveResult, RepoStack, RepositoryConfig, RepositoryInput, RepositoryUpdate, RequestId,
    RpcError, SubscriptionParams, SubscriptionResult, SuccessResponse, SystemInfoResult, Topic,
    WorkspaceCreateParams, WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult,
    WorkspaceGetParams, WorkspaceListResult, WorkspaceSummary, WorkspaceUpdateParams, classify,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::VERSION;
use crate::workspace_detect::{DetectError, detect_single_repo, detect_workspace};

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

fn error_text(id: Option<RequestId>, error: RpcError) -> String {
    to_text(&ErrorResponse::new(id, error))
}

/// Absent params count as `null`; a wrong shape is `-32602`. Positional
/// (array) params are never accepted: every method takes named params.
fn parse_params<P: DeserializeOwned>(params: Option<Value>) -> Result<P, RpcError> {
    let params = params.unwrap_or(Value::Null);
    if params.is_array() {
        return Err(RpcError::invalid_params("params must be an object"));
    }
    serde_json::from_value(params)
        .map_err(|err| RpcError::invalid_params(format!("invalid params: {err}")))
}

fn to_value<T: Serialize>(value: &T) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|_| RpcError::internal_error("failed to serialize response"))
}

fn map_store_error(err: store::StoreError) -> RpcError {
    match err {
        store::StoreError::NotFound(msg) => RpcError::not_found(msg),
        store::StoreError::AlreadyExists(msg) => RpcError::already_exists(msg),
        store::StoreError::InvalidData(msg) | store::StoreError::InvalidToml(msg) => {
            RpcError::invalid_params(msg)
        }
        other => RpcError::internal_error(other.to_string()),
    }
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
        created_at: detail.workspace.created_at,
        updated_at: detail.workspace.updated_at,
    }
}

impl Connection {
    /// Handle one text frame.
    pub async fn handle_text(&mut self, text: &str, ctx: &RpcContext) -> Outcome {
        match classify(text) {
            Incoming::Invalid(response) => Outcome::Reply(to_text(&response)),
            Incoming::Notification { .. } => Outcome::Silent,
            Incoming::Request { id, method, params } => {
                match self.dispatch(&method, params, ctx).await {
                    Dispatched::Ok(result) => {
                        Outcome::Reply(to_text(&SuccessResponse::new(id, result)))
                    }
                    Dispatched::Err(error) => Outcome::Reply(error_text(Some(id), error)),
                    Dispatched::Fatal(error) => Outcome::ReplyAndClose(error_text(Some(id), error)),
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
                    .map_err(map_store_error)?;
                to_value(&workspace_detail_from_store(created))?
            }
            methods::WORKSPACE_LIST => {
                parse_params::<<methods::WorkspaceList as Method>::Params>(params)?;
                let workspaces = ctx
                    .store
                    .list_workspaces()
                    .await
                    .map_err(map_store_error)?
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
                    .map_err(map_store_error)?;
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
                            repositories: params
                                .repositories
                                .map(|repos| repos.into_iter().map(repo_update_to_store).collect()),
                        },
                    )
                    .await
                    .map_err(map_store_error)?;
                to_value(&workspace_detail_from_store(updated))?
            }
            methods::REPO_ADD => {
                let params: RepoAddParams = parse_params(params)?;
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
                    .add_repository(&params.workspace_id, new_repo)
                    .await
                    .map_err(map_store_error)?;
                to_value(&repo_from_store(added))?
            }
            methods::REPO_REMOVE => {
                let params: RepoRemoveParams = parse_params(params)?;
                ctx.store
                    .remove_repository(&params.workspace_id, &params.repo_id)
                    .await
                    .map_err(map_store_error)?;
                to_value(&RepoRemoveResult {
                    workspace_id: params.workspace_id,
                    repo_id: params.repo_id,
                    removed: true,
                })?
            }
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
        let ctx = RpcContext {
            info: ServerInfo {
                data_dir: PathBuf::from("/data/Application Support/app.kern.desktop"),
                logs_dir: PathBuf::from("/data/Application Support/app.kern.desktop/logs"),
            },
            store,
        };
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
}
