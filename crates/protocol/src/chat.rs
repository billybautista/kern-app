//! Chat mode wire types (`chat.*` requests and `chat.event` / `chat.updated` notifications).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use specta_typescript::{Number, Unknown};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatPermission {
    ReadOnly,
    WriteCheckout,
    WriteWorktree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatStatus {
    Idle,
    Running,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageRole {
    User,
    Assistant,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageState {
    Queued,
    Sent,
    Final,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatSteerDelivery {
    Steered,
    Queued,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatRespondDecision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentFileChangeKindInfo {
    Created,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentRequestKindInfo {
    Permission,
    Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatusInfo {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlanEntryInfo {
    pub text: String,
    pub status: PlanStatusInfo,
}

/// Serializable wire mirror of normalized agent events (always redacted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEventInfo {
    #[serde(rename_all = "camelCase")]
    SessionStarted {
        session_id: String,
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    MessageDelta { text: String },
    /// A piece of the public summary of the reasoning, never persisted.
    #[serde(rename_all = "camelCase")]
    ReasoningDelta { text: String },
    /// The whole summary of one block of reasoning.
    #[serde(rename_all = "camelCase")]
    Reasoning { text: String },
    /// A piece of the output of a running command, never persisted.
    #[serde(rename_all = "camelCase")]
    CommandOutputDelta { call_id: String, text: String },
    /// The whole plan the agent keeps, each time it changes.
    #[serde(rename_all = "camelCase")]
    PlanUpdated { entries: Vec<PlanEntryInfo> },
    #[serde(rename_all = "camelCase")]
    Message {
        role: ChatMessageRole,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Unknown>)]
        structured_output: Option<Value>,
    },
    #[serde(rename_all = "camelCase")]
    ToolStarted {
        call_id: String,
        name: String,
        #[serde(default)]
        #[specta(type = Unknown)]
        input: Value,
    },
    #[serde(rename_all = "camelCase")]
    ToolFinished {
        call_id: String,
        name: String,
        #[serde(default)]
        #[specta(type = Unknown)]
        output: Value,
        #[serde(default)]
        is_error: bool,
    },
    #[serde(rename_all = "camelCase")]
    FileChanged {
        path: String,
        kind: AgentFileChangeKindInfo,
    },
    #[serde(rename_all = "camelCase")]
    Request {
        request_id: String,
        kind: AgentRequestKindInfo,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        details: Option<String>,
        #[serde(default)]
        #[specta(type = Unknown)]
        payload: Value,
    },
    #[serde(rename_all = "camelCase")]
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Number>)]
        input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Number>)]
        output_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Number>)]
        cache_read_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Number>)]
        cache_write_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    UsageWarning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_at: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    TurnCompleted {
        session_id: String,
        final_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<Unknown>)]
        structured_output: Option<Value>,
    },
    #[serde(rename_all = "camelCase")]
    TurnFailed {
        error_class: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reset_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub permission: ChatPermission,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub permission: ChatPermission,
    pub status: ChatStatus,
    pub title: String,
    pub working_dir: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendParams {
    pub chat_id: String,
    pub text: String,
    /// Switches the agent of the chat before this turn. When set, `model` and
    /// `effort` are applied together with it (`None` means the provider default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendResult {
    pub message_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSteerParams {
    pub chat_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatSteerResult {
    pub message_id: String,
    pub delivery: ChatSteerDelivery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatInterruptParams {
    pub chat_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatAckResult {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatRespondParams {
    pub chat_id: String,
    pub request_id: String,
    pub decision: ChatRespondDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatListResult {
    pub chats: Vec<ChatSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatGetParams {
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub before_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    #[specta(type = Number)]
    pub seq: i64,
    pub role: ChatMessageRole,
    pub text: String,
    pub state: ChatMessageState,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatGetResult {
    pub chat: ChatSummary,
    pub messages: Vec<ChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub next_before_seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatArchiveParams {
    pub chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatChangesParams {
    pub chat_id: String,
}

/// One file that differs from `HEAD` in the checkout of a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatFileChange {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
}

/// What the chat changed so far in its checkout, read from git.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatChangesResult {
    /// The current branch; missing on a detached `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub files: Vec<ChatFileChange>,
}

/// Params of `chat.event` (published on `chat:<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatEventParams {
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub seq: Option<i64>,
    /// The turn that produced the event, to match it with `turn.activity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub event: AgentEventInfo,
}

/// Params of `chat.updated` (published on `chat:<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatUpdatedParams {
    pub chat: ChatSummary,
}

/// Start of a system chat message that carries the Coordinator's notices.
/// The rest of the text is a JSON array of [`CoordinatorNoticeItem`]; the
/// app shows them in the user's language.
pub const COORDINATOR_NOTICE_PREFIX: &str = "[kern:notice]";

/// What the Coordinator tells the user about the work of a session. Each one
/// comes from what happened on the board, never from an agent saying so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoordinatorNotice {
    /// A task finished its work: its pull request waits for the user's merge.
    #[serde(rename_all = "camelCase")]
    PullRequestOpen { task: String, urls: Vec<String> },
    /// Half the tasks of the session finished their work.
    #[serde(rename_all = "camelCase")]
    Halfway { finished: u32, total: u32 },
    /// Every task that is not done waits only for the user's merge.
    #[serde(rename_all = "camelCase")]
    ReadyToMerge { count: u32 },
    /// A task stopped and needs a look.
    #[serde(rename_all = "camelCase")]
    Blocked { task: String, failed: bool },
    /// A task needs an answer from the user: `taskId` is the decision.
    #[serde(rename_all = "camelCase")]
    NeedsYou {
        task: String,
        feature_id: String,
        task_id: String,
        ask: String,
    },
    /// An agent went on with another model.
    #[serde(rename_all = "camelCase")]
    ModelChanged {
        task: String,
        agent: String,
        from: String,
        to: String,
    },
    /// Every task of the session is done.
    #[serde(rename_all = "camelCase")]
    AllDone { total: u32 },
}

/// One notice and the key that keeps it from being told twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorNoticeItem {
    pub key: String,
    pub notice: CoordinatorNotice,
}
