//! The backlog of a session (`thread.backlog*` and `thread.waves`).

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::features::TaskSizeInfo;
use crate::team::{ModelRef, TeamRole};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BacklogZone {
    /// Name of a repository of the project.
    pub repo: String,
    /// Folders or files inside it. None means the whole repository.
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BacklogItem {
    /// Identifies the item inside its backlog; `dependsOn` refers to it.
    pub key: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub criteria: Vec<String>,
    pub zones: Vec<BacklogZone>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub size: TaskSizeInfo,
    /// For very large requests, the stage the task belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The task of the session that does this item, once it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_id: Option<String>,
    /// What the developer agent will do, step by step, in the order it will do it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub developer_plan: Vec<String>,
    /// The dev of the team the Tech Lead gave this task to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
}

/// What one agent of the team does differently in this session: other models,
/// and rules added after the agent's and the project's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentAdvice {
    pub agent_id: String,
    /// Replaces the agent's models in this session. Empty keeps them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_chain: Vec<ModelRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
}

/// A place in the team of one plan: who works there, and with which models
/// when they differ from the agent's. Two seats can hold the same agent, each
/// in sessions of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PlanSeat {
    /// Stable inside the plan; tasks are given to it.
    pub id: String,
    /// The team agent that works in this seat.
    pub agent_id: String,
    pub role: TeamRole,
    /// How the plan and the board name it, like "Dev 2".
    pub label: String,
    /// Empty means the agent's own models, with the session's changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_chain: Vec<ModelRef>,
}

/// A change to the seats of a plan before it is approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SeatChange {
    /// One more dev, working as this agent of the team.
    Add {
        #[serde(rename = "agentId")]
        agent_id: String,
    },
    /// The seat goes; its tasks go to the other devs.
    Remove {
        #[serde(rename = "seatId")]
        seat_id: String,
    },
    /// Other models for this seat only. Empty goes back to the agent's.
    Models {
        #[serde(rename = "seatId")]
        seat_id: String,
        #[serde(rename = "modelChain")]
        model_chain: Vec<ModelRef>,
    },
}

/// One agent of the team as this plan runs it, with its rules by layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PlanAgentInfo {
    pub id: String,
    pub name: String,
    pub role: TeamRole,
    pub specialty: String,
    /// The models it runs with in this session, primary first.
    pub model_chain: Vec<ModelRef>,
    /// The session changed its models.
    pub models_changed: bool,
    pub agent_rules: Vec<String>,
    pub project_rules: Vec<String>,
    pub session_rules: Vec<String>,
}

/// How big the request behind a backlog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BacklogKind {
    /// One task: it starts by itself.
    Task,
    /// Several tasks: the user confirms the plan.
    #[default]
    Set,
    /// Stages of tasks: only the first is detailed.
    Stages,
}

/// The route the tasks of a plan follow through the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRoute {
    /// Developer, checks and review, with no architecture step.
    Short,
    /// The workflow of the project as it is.
    Full,
}

/// A step where the proposal differs from the workflow of the project: another
/// agent or model than the project default, with the reason. A step that runs
/// as the project says has no entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StepAdvice {
    /// Id of the step in the workflow.
    pub step: String,
    pub agent: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Why this setup fits the request, or what to change.
    pub note: String,
    /// Rules for this step in this feature, replacing the ones of the project
    /// workflow. Empty keeps the project's. `provider` is empty for a step
    /// that has no agent (the pull request) and is only given rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
}

/// A step of the workflow a plan will run, with the rules the project gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PlanStepInfo {
    pub id: String,
    /// Name of the agent, or of the Kern step when it has none.
    pub agent: String,
    /// Who runs the step, with the plan's exception applied. Empty for a
    /// Kern step that has no agent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// What the agent of the step does, from the project workflow. Empty for
    /// a Kern step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub responsibility: String,
}

/// Where a plan is: first what to do is understood, then the workflow is chosen,
/// then the tasks are written. The user confirms each one before the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BacklogPhase {
    Understanding,
    Workflow,
    #[default]
    Tasks,
}

/// How much of the team a request needs. A single task has no plan: the chat
/// does it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanLevel {
    /// The Tech Lead plans it alone and devs build it.
    Medium,
    /// The Coordinator understands it and proposes the team; the Tech Lead
    /// writes the tasks.
    Large,
}

/// What the orchestrator understood of the request, before proposing anything.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Understanding {
    pub goal: String,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default)]
    pub out_of_scope: Vec<String>,
    #[serde(default)]
    pub assumptions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Backlog {
    pub thread_id: String,
    pub version: u32,
    pub items: Vec<BacklogItem>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_branch: Option<String>,
    /// What the orchestrator proposes, in one paragraph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Questions to answer before this version can be approved.
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub stages: Vec<BacklogStage>,
    /// One task, several or stages; Kern derives it from the proposal.
    #[serde(default)]
    pub kind: BacklogKind,
    /// Steps whose agent or model differ from the project workflow. Empty when
    /// the project workflow runs as it is.
    #[serde(default)]
    pub advice: Vec<StepAdvice>,
    /// The steps the plan will run, to show and edit their rules. Filled when
    /// the plan is read, not stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflow_steps: Vec<PlanStepInfo>,
    /// The route the proposal takes; absent in plans made before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<WorkflowRoute>,
    /// Why that route fits the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_reason: Option<String>,
    /// How the tasks reach the user: a pull request each, or one at the end.
    /// Plans saved before it existed deliver everything together.
    #[serde(default)]
    pub delivery: DeliveryMode,
    /// Why the Tech Lead chose that delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_reason: Option<String>,
    /// The step the plan is in. Confirming it moves to the next one.
    #[serde(default)]
    pub phase: BacklogPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub understanding: Option<Understanding>,
    /// The change of the user that produced this version, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<PlanEdit>,
    /// What the agents of the team do differently in this session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team_advice: Vec<AgentAdvice>,
    /// The team as this plan runs it. Filled when the plan is read, not stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team: Vec<PlanAgentInfo>,
    /// How much of the team the request needs. Absent in plans made before
    /// levels, which confirm each step apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<PlanLevel>,
    /// Why this team, in words for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_reason: Option<String>,
    /// Who works on this plan. Empty in plans made before seats: those give
    /// each task to an agent of the team.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<PlanSeat>,
}

/// A change the user made to the plan itself, recorded in the version it creates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlanEdit {
    /// The request was reclassified.
    Classified { from: BacklogKind, to: BacklogKind },
    /// The agent and model suggested for one step were replaced.
    Advised {
        step: String,
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// The rules of one step were rewritten for this feature.
    Ruled { step: String },
    /// The models or rules of one agent of the team changed for this session.
    AgentChanged {
        #[serde(rename = "agentId")]
        agent_id: String,
    },
    /// A task was given to another dev.
    Assigned { key: String, assignee: String },
    /// The tasks reach the user another way.
    Delivery { delivery: DeliveryMode },
    /// The plan was made again for another level.
    Level { level: PlanLevel },
    /// A dev joined the plan.
    SeatAdded { label: String },
    /// A seat left the plan and its tasks went to the others.
    SeatRemoved { label: String },
    /// A seat works with other models.
    SeatModels { label: String },
}

/// How the tasks of a plan reach the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    /// Each task opens its own pull request, reviewed by another dev; the
    /// task is done when the user merges it.
    PerTask,
    /// The tasks meet in a session branch and open one pull request per
    /// repository at the end.
    #[default]
    Combined,
}

/// A part of a very large request. Only one is detailed and built at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BacklogStage {
    pub name: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogMessageParams {
    pub thread_id: String,
    /// What to change. Without it the orchestrator works from the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// A task of the session to split. Confirming the backlog cancels it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_feature_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogMessageResult {
    /// The orchestrator works in the background; see `thread.backlog_versions`.
    pub started: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogVersionsResult {
    /// Oldest first.
    pub versions: Vec<Backlog>,
    /// The orchestrator is preparing a new version.
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogApproveParams {
    pub thread_id: String,
    pub version: u32,
    /// Confirms the tasks even though a repository has work that new
    /// worktrees would not get (see `thread.local_work`).
    #[serde(default)]
    pub ignore_local_work: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogResult {
    /// The latest version, if the session has a backlog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backlog: Option<Backlog>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBacklogSaveParams {
    pub thread_id: String,
    pub items: Vec<BacklogItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanClassifyParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    pub kind: BacklogKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanSeatParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    pub change: SeatChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanLevelParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    pub level: PlanLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanAdviseParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    /// Id of the workflow step whose advice changes.
    pub step: String,
    pub provider: String,
    /// None means the default model of the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanRulesParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    pub step: String,
    /// The rules of the step for this feature. Empty goes back to the project's.
    pub rules: Vec<String>,
}

/// Changes one agent of the team for this session only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanAgentParams {
    pub thread_id: String,
    /// The version the user was looking at; it must still be the latest.
    pub version: u32,
    pub agent_id: String,
    /// Empty goes back to the agent's models.
    #[serde(default)]
    pub model_chain: Vec<ModelRef>,
    /// Rules for this session, added to the agent's and the project's.
    #[serde(default)]
    pub rules: Vec<String>,
}

/// Changes how the tasks of a plan that is not confirmed reach the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanDeliveryParams {
    pub thread_id: String,
    pub version: u32,
    pub delivery: DeliveryMode,
}

/// Gives one task of the plan to another dev of the team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPlanAssignParams {
    pub thread_id: String,
    pub version: u32,
    pub key: String,
    pub assignee: String,
}

/// Computed from the latest backlog and the current state of its tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWavesResult {
    pub waves: Vec<Vec<String>>,
    pub critical_path: Vec<String>,
    /// Blocked items and everything that waits for them.
    pub held: Vec<String>,
    #[serde(default)]
    pub queued: Vec<QueuedTask>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StageModelCost {
    pub model: String,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StageTask {
    pub key: String,
    pub title: String,
    pub feature_id: String,
    pub status: String,
    pub criteria: Vec<String>,
    pub active_seconds: u32,
    pub models: Vec<StageModelCost>,
}

/// The commit of the session branch in one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StageHead {
    pub repo: String,
    pub sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StagePr {
    pub repo: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StageDelivery {
    /// Every task is integrated.
    pub ready: bool,
    pub tasks: Vec<StageTask>,
    pub wave_seconds: Vec<u32>,
    pub heads: Vec<StageHead>,
    /// Set while the approval matches the current commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    pub prs: Vec<StagePr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeliveryApproveParams {
    pub thread_id: String,
    /// The commits the user looked at, from `thread.delivery_get`.
    pub heads: Vec<StageHead>,
    /// The user tried what was integrated.
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDeliveryRejectParams {
    pub thread_id: String,
    /// The task the problem is about.
    pub key: String,
    pub note: String,
}

/// Why a task of a confirmed backlog has not started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTask {
    pub key: String,
    /// `dependencies`, `blocked`, `zone`, `concurrency` or `pending_decisions`.
    pub reason: String,
}
