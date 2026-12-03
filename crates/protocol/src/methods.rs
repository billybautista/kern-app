//! Requests: method names, params and results.

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;

use crate::providers::{ProvidersListResult, ProvidersRefreshResult};
use crate::tasks::{
    HumanTaskItem, InboxListParams, InboxListResult, TaskGetParams, TaskRespondParams,
    TaskRespondResult,
};
use crate::topic::Topic;
use crate::workspaces::{
    RepoAddParams, RepoRemoveParams, RepoRemoveResult, RepositoryConfig, WorkspaceCreateParams,
    WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult, WorkspaceGetParams,
    WorkspaceListResult, WorkspaceUpdateParams,
};

pub const HANDSHAKE: &str = "handshake";
pub const PING: &str = "ping";
pub const SYSTEM_INFO: &str = "system.info";
pub const SUBSCRIBE: &str = "subscribe";
pub const UNSUBSCRIBE: &str = "unsubscribe";
pub const WORKSPACE_DETECT: &str = "workspace.detect";
pub const WORKSPACE_CREATE: &str = "workspace.create";
pub const WORKSPACE_LIST: &str = "workspace.list";
pub const WORKSPACE_GET: &str = "workspace.get";
pub const WORKSPACE_UPDATE: &str = "workspace.update";
pub const REPO_ADD: &str = "repo.add";
pub const REPO_REMOVE: &str = "repo.remove";
pub const INBOX_LIST: &str = "inbox.list";
pub const TASK_GET: &str = "task.get";
pub const TASK_RESPOND: &str = "task.respond";
pub const PROVIDERS_LIST: &str = "providers.list";
pub const PROVIDERS_REFRESH: &str = "providers.refresh";

/// Every request method name.
pub const ALL: [&str; 17] = [
    HANDSHAKE,
    PING,
    SYSTEM_INFO,
    SUBSCRIBE,
    UNSUBSCRIBE,
    WORKSPACE_DETECT,
    WORKSPACE_CREATE,
    WORKSPACE_LIST,
    WORKSPACE_GET,
    WORKSPACE_UPDATE,
    REPO_ADD,
    REPO_REMOVE,
    INBOX_LIST,
    TASK_GET,
    TASK_RESPOND,
    PROVIDERS_LIST,
    PROVIDERS_REFRESH,
];

/// A request method: its wire name and its params/result types.
pub trait Method {
    const NAME: &'static str;
    type Params: Type;
    type Result: Type;
}

pub struct Handshake;
pub struct Ping;
pub struct SystemInfo;
pub struct Subscribe;
pub struct Unsubscribe;
pub struct WorkspaceDetect;
pub struct WorkspaceCreate;
pub struct WorkspaceList;
pub struct WorkspaceGet;
pub struct WorkspaceUpdate;
pub struct RepoAdd;
pub struct RepoRemove;
pub struct InboxList;
pub struct TaskGet;
pub struct TaskRespond;
pub struct ProvidersList;
pub struct ProvidersRefresh;

impl Method for Handshake {
    const NAME: &'static str = HANDSHAKE;
    type Params = HandshakeParams;
    type Result = HandshakeResult;
}

impl Method for Ping {
    const NAME: &'static str = PING;
    type Params = EmptyParams;
    type Result = Pong;
}

impl Method for SystemInfo {
    const NAME: &'static str = SYSTEM_INFO;
    type Params = EmptyParams;
    type Result = SystemInfoResult;
}

impl Method for Subscribe {
    const NAME: &'static str = SUBSCRIBE;
    type Params = SubscriptionParams;
    type Result = SubscriptionResult;
}

impl Method for Unsubscribe {
    const NAME: &'static str = UNSUBSCRIBE;
    type Params = SubscriptionParams;
    type Result = SubscriptionResult;
}

impl Method for WorkspaceDetect {
    const NAME: &'static str = WORKSPACE_DETECT;
    type Params = WorkspaceDetectParams;
    type Result = WorkspaceDetectResult;
}

impl Method for WorkspaceCreate {
    const NAME: &'static str = WORKSPACE_CREATE;
    type Params = WorkspaceCreateParams;
    type Result = WorkspaceDetail;
}

impl Method for WorkspaceList {
    const NAME: &'static str = WORKSPACE_LIST;
    type Params = EmptyParams;
    type Result = WorkspaceListResult;
}

impl Method for WorkspaceGet {
    const NAME: &'static str = WORKSPACE_GET;
    type Params = WorkspaceGetParams;
    type Result = WorkspaceDetail;
}

impl Method for WorkspaceUpdate {
    const NAME: &'static str = WORKSPACE_UPDATE;
    type Params = WorkspaceUpdateParams;
    type Result = WorkspaceDetail;
}

impl Method for RepoAdd {
    const NAME: &'static str = REPO_ADD;
    type Params = RepoAddParams;
    type Result = RepositoryConfig;
}

impl Method for RepoRemove {
    const NAME: &'static str = REPO_REMOVE;
    type Params = RepoRemoveParams;
    type Result = RepoRemoveResult;
}

impl Method for InboxList {
    const NAME: &'static str = INBOX_LIST;
    type Params = InboxListParams;
    type Result = InboxListResult;
}

impl Method for TaskGet {
    const NAME: &'static str = TASK_GET;
    type Params = TaskGetParams;
    type Result = HumanTaskItem;
}

impl Method for TaskRespond {
    const NAME: &'static str = TASK_RESPOND;
    type Params = TaskRespondParams;
    type Result = TaskRespondResult;
}

impl Method for ProvidersList {
    const NAME: &'static str = PROVIDERS_LIST;
    type Params = EmptyParams;
    type Result = ProvidersListResult;
}

impl Method for ProvidersRefresh {
    const NAME: &'static str = PROVIDERS_REFRESH;
    type Params = EmptyParams;
    type Result = ProvidersRefreshResult;
}

/// Optional identification of the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeParams {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HandshakeResult {
    pub protocol_version: u32,
    /// Version of kernd.
    pub server_version: String,
}

/// Returned in the `data` of the version-mismatch error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolVersionMismatchData {
    pub supported_version: u32,
    pub received_version: u32,
}

/// Params of methods that take none. Accepts `null` and `{}` (the caller
/// treats absent params as `null`) and rejects anything else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Type)]
pub struct EmptyParams {}

impl<'de> Deserialize<'de> for EmptyParams {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EmptyVisitor;

        impl<'de> Visitor<'de> for EmptyVisitor {
            type Value = EmptyParams;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("no params, null or an empty object")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(EmptyParams {})
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(EmptyParams {})
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                if map.next_key::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("params must be empty"));
                }
                Ok(EmptyParams {})
            }
        }

        deserializer.deserialize_any(EmptyVisitor)
    }
}

/// Result of `ping`: the literal `"pong"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Pong {
    #[serde(rename = "pong")]
    Pong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfoResult {
    /// Version of kernd.
    pub version: String,
    pub protocol_version: u32,
    /// Absolute path of the data directory.
    pub data_dir: String,
    /// Absolute path of the logs directory (`<dataDir>/logs`).
    pub logs_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionParams {
    pub topic: Topic,
}

/// The topics the connection is subscribed to after the call, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionResult {
    pub topics: Vec<Topic>,
}
