//! Feature lifecycle, workflow execution, brief and feature notification wire types.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use specta_typescript::{Number, Unknown};

use crate::tasks::FeatureStatus;
use crate::workflows::{WorkflowStepKindInfo, WorkflowSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKindInfo {
    Image,
    Link,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureAttachmentInput {
    pub kind: AttachmentKindInfo,
    pub name: String,
    pub location: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureCreateParams {
    pub workspace_id: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<FeatureAttachmentInput>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureApplyWorkflowParams {
    pub feature_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    /// Revision of a stored workflow draft. Exclusive with `yaml` and `template_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_revision: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureIdParams {
    pub feature_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureCancelParams {
    pub feature_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureListParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSummary {
    pub id: String,
    pub workspace_id: String,
    pub readable_id: String,
    pub title: String,
    pub status: FeatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureListResult {
    pub features: Vec<FeatureSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StepExecutionStatus {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureStepInfo {
    pub id: String,
    pub kind: WorkflowStepKindInfo,
    pub label: String,
    pub status: StepExecutionStatus,
    pub cycle: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeStateInfo {
    Active,
    Removed,
    Kept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureWorktreeInfo {
    pub repo_id: String,
    pub path: String,
    pub branch: String,
    pub state: WorktreeStateInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureDeliveryInfo {
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TaskSizeInfo {
    Small,
    Normal,
    Delicate,
}

/// A finished task is work done, not work verified: Kern verifies afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatusInfo {
    Pending,
    Running,
    Done,
    Failed,
}

/// One task of a repository plan, in execution order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureTaskInfo {
    pub id: String,
    /// The workflow step that runs the task.
    pub step_id: String,
    pub repo_id: String,
    pub title: String,
    pub size: TaskSizeInfo,
    pub status: TaskStatusInfo,
    /// Provider the next attempt of the task uses. Empty when the workflow has
    /// no write agent for the repository.
    #[serde(default)]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The user chose this provider and model for the task.
    #[serde(default)]
    pub model_chosen: bool,
    /// Failed turns of the task in the current run.
    #[serde(default)]
    pub attempts: u32,
    /// The next attempt uses the model of the size above.
    #[serde(default)]
    pub escalated: bool,
}

/// Params of `feature.set_task_model`. Without `provider` the choice is cleared
/// and the task goes back to the model of its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSetTaskModelParams {
    pub feature_id: String,
    pub repo_id: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSetTaskModelResult {
    pub task: FeatureTaskInfo,
    /// The task is running: the change applies to its next attempt.
    pub applies_to_next_attempt: bool,
    /// Text to show the user.
    pub message: String,
}

/// Result of `feature.planned_tasks`: the tasks of the latest plan with what
/// each one will use. Works before the plan is approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeaturePlannedTasksResult {
    pub tasks: Vec<FeatureTaskInfo>,
}

/// A feature waiting for a provider that reached its usage limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LimitWaitInfo {
    pub provider: String,
    /// When the wait ends (RFC 3339). It is a guess when the provider gave no time.
    pub reset_at: String,
}

/// An agent of a running feature that goes on with a fallback model because
/// its primary cannot run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelFallbackInfo {
    pub agent: String,
    /// The model that cannot run, as "provider (model)".
    pub from: String,
    /// The provider it goes on with.
    pub provider: String,
    /// The model it goes on with, as "provider (model)".
    pub to: String,
    /// When the primary can run again (RFC 3339), if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// The kind of slot a queued feature waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WorkSlotInfo {
    Agent,
    Heavy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureDurationsInfo {
    #[specta(type = Number)]
    pub execution_ms: i64,
    #[specta(type = Number)]
    pub elapsed_ms: i64,
    #[specta(type = Number)]
    pub total_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureDetail {
    pub id: String,
    pub workspace_id: String,
    pub readable_id: String,
    pub title: String,
    pub status: FeatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub description: String,
    pub attachments: Vec<FeatureAttachmentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkflowSummary>,
    pub steps: Vec<FeatureStepInfo>,
    pub worktrees: Vec<FeatureWorktreeInfo>,
    pub deliveries: Vec<FeatureDeliveryInfo>,
    pub durations: FeatureDurationsInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_approved_version: Option<u32>,
    /// Active delivery revision. Absent until Kern prepares pull requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_revision: Option<u32>,
    /// Tasks of the repository plans, repository by repository in execution
    /// order. Absent when the plans have no tasks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<FeatureTaskInfo>,
    /// Set while the feature waits in the work queue. `feature.updated` is
    /// published when it starts and stops waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<WorkSlotInfo>,
    /// Set while the feature waits for a provider to leave its usage limit.
    /// `feature.updated` is published when it starts and stops waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_wait: Option<LimitWaitInfo>,
    /// Set while an agent of the feature runs on a fallback model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<ModelFallbackInfo>,
    /// Absent for the tasks of a backlog and for briefs without a size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<FeatureSizeInfo>,
    /// For a task of a confirmed plan that has not started: Kern starts it by
    /// itself, and this says why it has not yet (`dependencies`, `blocked`,
    /// `zone`, `concurrency`, `pending_decisions`) or `starting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_queue: Option<String>,
}

// --- Task size ---

/// How much a whole task asks for. Not the size of a plan step (`TaskSizeInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ScopeSizeInfo {
    Small,
    Normal,
    Large,
}

/// Why a task cannot take the short route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ScopeRiskInfo {
    ProductDecision,
    SchemaChange,
    CrossRepoContract,
    Permissions,
    Payments,
    NewConfiguration,
    /// A criterion can only be proven with the app running. Set by Kern.
    ServicesRequired,
    /// A criterion is for the user to test. Set by Kern.
    ManualCriteria,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSizeInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<ScopeSizeInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What the user picked instead of the suggestion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ScopeSizeInfo>,
    /// What Kern runs.
    pub effective: ScopeSizeInfo,
    /// Why a small task became normal. Empty when it did not.
    pub promotion_reasons: Vec<ScopeRiskInfo>,
    /// The user asked to split it into a backlog and has not confirmed yet.
    pub split_requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSetSizeParams {
    pub feature_id: String,
    pub brief_version: u32,
    pub size: ScopeSizeInfo,
}

// --- Setter Brief types ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMethod {
    Unit,
    Integration,
    E2e,
    Playwright,
    Maestro,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BriefAffectedRepo {
    pub repo: String,
    pub reason: String,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BriefUseCase {
    pub title: String,
    pub description: String,
    pub edge_case: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BriefAcceptanceCriterion {
    pub id: String,
    pub statement: String,
    pub verification: VerificationMethod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BriefQuestion {
    pub id: String,
    pub question: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Brief {
    pub affected_repos: Vec<BriefAffectedRepo>,
    pub summary: String,
    pub use_cases: Vec<BriefUseCase>,
    pub acceptance_criteria: Vec<BriefAcceptanceCriterion>,
    pub questions: Vec<BriefQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_template: Option<String>,
    /// Briefs written before task sizes have none of these three.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_size: Option<ScopeSizeInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_risks: Option<Vec<ScopeRiskInfo>>,
    /// For a task of a plan: the Features Plan the user confirmed for the
    /// whole request. The task is one part of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features_plan: Option<crate::Understanding>,
    /// For a task of a plan: the steps for the developer the user confirmed
    /// in the Technical Plan, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub developer_plan: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BriefVersion {
    pub version: u32,
    pub brief: Brief,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBriefParams {
    pub feature_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBriefVersionsResult {
    pub versions: Vec<BriefVersion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBriefMessageParams {
    pub feature_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBriefMessageResult {
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBriefApproveParams {
    pub feature_id: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureFindingsParams {
    pub feature_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FindingObservationInfo {
    pub cycle: u32,
    pub execution_key: String,
    pub severity: String,
    pub line: u32,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_reason: Option<String>,
    pub blocking: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FindingResponseInfo {
    pub cycle: u32,
    pub execution_key: String,
    pub status: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproduction_test: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproduction_result: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepairAttemptInfo {
    pub execution_key: String,
    pub repo_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub stage: String,
    pub agent_id: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub status: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FindingInfo {
    pub finding_id: String,
    pub repo_id: String,
    pub file: String,
    pub line: u32,
    pub category: String,
    pub title: String,
    pub severity: String,
    pub blocking: bool,
    pub status: String,
    pub detail: String,
    pub recommendation: String,
    pub observations: Vec<FindingObservationInfo>,
    pub responses: Vec<FindingResponseInfo>,
    pub attempts: Vec<RepairAttemptInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureFindingsResult {
    pub feature_id: String,
    pub findings: Vec<FindingInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct StepTimeInfo {
    pub step_id: String,
    #[specta(type = Number)]
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageInfo {
    pub agent_id: String,
    pub role: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Time of its turns. Absent when one of them has no measure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub execution_ms: Option<i64>,
    /// Runs of its steps, repairs included.
    pub cycles: u32,
}

/// What one task of the plan, or one fix task, took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskUsageInfo {
    pub repo_id: String,
    pub task_id: String,
    pub title: String,
    pub agent_id: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub execution_ms: Option<i64>,
    /// Turns it needed.
    pub cycles: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReportPullRequest {
    pub repo_id: String,
    #[specta(type = Number)]
    pub number: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ReportCriterion {
    pub criterion_id: String,
    pub revision: u32,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureReport {
    pub feature_id: String,
    pub status: FeatureStatus,
    #[specta(type = Number)]
    pub execution_ms: i64,
    pub step_times: Vec<StepTimeInfo>,
    pub human_interventions: u32,
    pub cycles: u32,
    pub attempts: Vec<RepairAttemptInfo>,
    pub usage_by_agent: Vec<AgentUsageInfo>,
    pub usage_by_task: Vec<TaskUsageInfo>,
    pub pull_requests: Vec<ReportPullRequest>,
    pub criteria: Vec<ReportCriterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver_reason: Option<String>,
    pub delivery_revision: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureReportParams {
    pub feature_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRevisionParams {
    pub feature_id: String,
    pub revision: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRejectCriterionParams {
    pub feature_id: String,
    pub revision: u32,
    pub criterion_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRequestChangeParams {
    pub feature_id: String,
    pub revision: u32,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureReasonParams {
    pub feature_id: String,
    pub revision: u32,
    pub reason: String,
}

// --- Feature notifications ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FeatureEventKind {
    StepStarted,
    StepFinished,
    StepFailed,
    AgentEvent,
    BriefVersion,
    Delivery,
    Worktree,
    Setup,
    Escalation,
    /// A Reviewer corrected small findings, or its correction was discarded.
    ReviewFix,
    /// A small task became normal: `from`, `to`, `reasonCodes` and `briefVersion`.
    #[serde(rename = "taskSizePromoted")]
    TaskSizePromoted,
}

/// Params of `feature.event` (published on `feature:<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureEventParams {
    pub feature_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Number>)]
    pub seq: Option<i64>,
    pub kind: FeatureEventKind,
    /// Set on `agent_event`: the turn that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[specta(type = Unknown)]
    pub payload: Value,
}

/// Params of `feature.updated` (published on `feature:<id>` and `system`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureUpdatedParams {
    pub feature: FeatureSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowAssignmentInfo {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSuggestWorkflowResult {
    pub revision: u32,
    pub brief_version: u32,
    pub template_id: String,
    pub yaml: String,
    pub rationale: String,
    pub assignments: Vec<WorkflowAssignmentInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureUpdateWorkflowDraftParams {
    pub feature_id: String,
    pub revision: u32,
    pub yaml: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FeatureUpdateWorkflowDraftResult {
    pub applied: bool,
    pub revision: u32,
    pub yaml: String,
    pub issues: Vec<crate::workflows::WorkflowIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInstallResult {
    pub status: String,
    pub path: String,
}
