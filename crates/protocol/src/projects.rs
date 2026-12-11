//! Projects, their threads and their board (`project.*` and `thread.*`).
//!
//! A task is a feature on the wire: `feature` is the name of the older API.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::chat::{AgentRequestKindInfo, ChatPermission, ChatStatus};
use crate::features::FeatureSummary;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// The project for loose work. Every workspace has one and it cannot be deleted.
    pub is_general: bool,
    /// The only repositories its chats and tasks see. One can be in several projects.
    pub repo_ids: Vec<String>,
    /// The workflow of the project. Absent while it uses the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_yaml: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateParams {
    pub workspace_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Absent takes every repository of the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListParams {
    pub workspace_id: String,
}

/// General comes first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListResult {
    pub projects: Vec<ProjectInfo>,
}

/// Only the given fields change. An empty `goal` clears it and `repoIds` replaces the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateParams {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_ids: Option<Vec<String>>,
    /// Validated against the repositories the project ends up with. Empty goes
    /// back to the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_yaml: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIdParams {
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleteResult {
    /// Threads that went to General.
    pub moved_threads: u32,
}

/// With `force`, what the session still runs is stopped and its worktrees are
/// removed, uncommitted work included. Without it, a session with running tasks
/// is not deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteParams {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeleteResult {
    /// Tasks that went with the thread.
    pub deleted_tasks: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BoardColumnInfo {
    /// The planner details the task, or it waits for the tasks it depends on.
    Backlog,
    /// Planned: it waits for a developer.
    Todo,
    InProgress,
    Review,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BoardWaitInfo {
    User,
    /// Tasks of the plan it depends on have not finished.
    Dependencies,
    /// A task of the plan it depends on is blocked.
    DependencyBlocked,
    /// Another task in course touches the same files.
    Zone,
    AgentSlot,
    HeavySlot,
    UsageLimit,
    Paused,
    Blocked,
    Interrupted,
    Failed,
    /// Its pull request is open: the user's merge makes it done.
    Merge,
    /// Its pull request was closed without merging.
    PullRequestClosed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BoardCard {
    pub thread_id: String,
    pub feature: FeatureSummary,
    pub column: BoardColumnInfo,
    /// What the task waits for. Absent while it moves on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<BoardWaitInfo>,
    /// Name of the workflow step in course: who is working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    /// The agents at work on the task now, several when developers run in
    /// parallel. Empty while it waits or once it is done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<BoardAgentInfo>,
    /// Every agent of the task's workflow (Tech Lead, developer, reviewer), in
    /// order, with how far each one is. Empty for a task without a workflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crew: Vec<BoardCrewMember>,
    /// The last thing an agent of the task did, already redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// Repositories with a worktree for the task. Empty until it starts.
    pub repo_ids: Vec<String>,
    pub subtasks_done: u32,
    pub subtasks_total: u32,
    /// The pull requests of a task delivered on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pr_urls: Vec<String>,
}

/// One agent of a task's workflow, shown on its card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BoardCrewMember {
    /// The workflow step the agent runs (`architect`, `developer`, `reviewer`).
    pub step_id: String,
    /// The agent's name in the team.
    pub name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub state: BoardCrewState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BoardCrewState {
    /// Its step has not come yet, or the task waits before it.
    Waiting,
    Working,
    Done,
    /// The task is blocked or failed on its step.
    Stuck,
}

/// An agent at work on a task of the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BoardAgentInfo {
    /// Name of the agent in the workflow of the task.
    pub role: String,
    pub provider: String,
    /// The model in use, the one of the task size included. None is the
    /// provider's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The part of the work it does when developers run in parallel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// Cancelled tasks are not on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BoardResult {
    pub cards: Vec<BoardCard>,
}

/// What the plan of a session waits for from the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanWaiting {
    /// The planner asked questions before it can propose tasks.
    Questions,
    /// The plan is proposed and waits to be confirmed.
    Approval,
}

/// A conversation (`chatId`) and its tasks. The user sees it as a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadInfo {
    pub id: String,
    pub project_id: String,
    pub workspace_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// Whether the agent of the conversation is working or idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_status: Option<ChatStatus>,
    /// What the agent of the conversation waits for the user to answer, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_waiting: Option<AgentRequestKindInfo>,
    /// What the latest plan of the session waits for, if it is not confirmed yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_waiting: Option<PlanWaiting>,
    /// Providers the conversation has run with, the first one used first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<String>,
    /// In the order they were created. Empty while the conversation is only questions.
    pub features: Vec<FeatureSummary>,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Opens a conversation in a project. Its messages go through `chat.*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCreateParams {
    pub project_id: String,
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
pub struct ThreadListParams {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
}

/// The most recently used first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListResult {
    pub threads: Vec<ThreadInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMoveParams {
    pub thread_id: String,
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadIdParams {
    pub thread_id: String,
}
