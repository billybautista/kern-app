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
