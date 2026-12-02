//! Kern app <-> kernd API.
//!
//! JSON-RPC 2.0 over WebSocket: requests with an id and a response, server
//! notifications, and topic subscriptions. This crate is the single source of
//! truth of the contract: the TypeScript types in `packages/protocol-ts` are
//! generated from it by `crates/protocol-gen`.
//!
//! It is a pure library: no IO and no runtime dependencies.

pub mod envelope;
pub mod error;
pub mod incoming;
pub mod methods;
pub mod notifications;
pub mod topic;
pub mod workspaces;

pub use envelope::{
    ErrorResponse, JsonRpcVersion, Notification, Request, RequestId, SuccessResponse,
};
pub use error::{ErrorCode, RpcError};
pub use incoming::{Incoming, classify};
pub use methods::{
    ClientInfo, EmptyParams, Handshake, HandshakeParams, HandshakeResult, Method, Ping, Pong,
    ProtocolVersionMismatchData, RepoAdd, RepoRemove, Subscribe, SubscriptionParams,
    SubscriptionResult, SystemInfo, SystemInfoResult, Unsubscribe, WorkspaceCreate,
    WorkspaceDetect, WorkspaceGet, WorkspaceList, WorkspaceUpdate,
};
pub use notifications::{
    LogLevel, NotificationSpec, ServerNotification, SystemLog, SystemLogParams,
};
pub use topic::{Topic, TopicError};
pub use workspaces::{
    DetectedRepository, PackageManager, RepoAddParams, RepoCommands, RepoRemoveParams,
    RepoRemoveResult, RepoStack, RepositoryConfig, RepositoryInput, RepositoryUpdate,
    WorkspaceCreateParams, WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult,
    WorkspaceGetParams, WorkspaceListResult, WorkspaceSummary, WorkspaceUpdateParams,
};

/// Version of the wire protocol. Client and server must match exactly.
/// Bump it on any incompatible change.
pub const PROTOCOL_VERSION: u32 = 1;
