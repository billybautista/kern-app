//! SQLite persistence layer for Kern.

pub mod activity;
pub mod backlogs;
pub mod chat_waits;
pub mod chats;
pub mod db;
pub mod deliveries;
pub mod engine_recovery;
pub mod engine_state;
pub mod error;
pub mod f12b;
pub mod f12d;
pub mod f12e;
pub mod f12f;
pub mod f14c;
pub mod features;
pub mod human_tasks;
pub mod models;
pub mod project_knowledge;
pub mod projects;
pub mod repositories;
pub mod review_state;
pub mod role_settings;
pub mod task_sizes;
pub mod team;
pub mod threads;
pub mod transition;
pub mod workspace_toml;
pub mod workspaces;
pub mod worktrees;

pub use activity::ActivityFeatureRecord;
pub use backlogs::BacklogRecord;
pub use chats::{
    ChatEventRecord, ChatMessagePage, ChatMessageRecord, ChatMessageRole, ChatMessageState,
    ChatPermission, ChatRecord, ChatStatus, NewChat,
};
pub use db::{SUPPORTED_SCHEMA_VERSION, Store};
pub use deliveries::{FeatureDeliveryRecord, UpsertFeatureDelivery};
pub use engine_recovery::{
    BeginRepoTurn, BriefAdjustmentReceipt, BriefApprovalReceipt, CycleCapResumeReceipt,
    EnableWorkflowReceipt, FeatureStepRepoTurnRecord, PublishedBrief, RepoTurnStatus,
    RepoTurnUpdate, StartSnapshot, StartWorkflow, StepFailureAction, StepFailureReceipt,
    TechnicalBlockReceipt,
};
pub use engine_state::{
    AgentSessionRecord, AttachmentKind, FeatureAttachmentRecord, FeatureBriefMessageRecord,
    FeatureBriefRecord, FeatureStepRecord, FeatureWorkflowRecord, NewFeatureAttachment, StepStatus,
    UpsertFeatureStep,
};
pub use error::StoreError;
pub use f12b::{
    CriterionEvidenceRecord, DelegatedCommandRecord, FeaturePlanRecord, ServicePermissionRecord,
    SetupRunRecord, StepBudgetRecord, VerificationResultRecord, WorkflowDraftRecord, new_row_id,
};
pub use f12d::{FeatureTaskRecord, FeatureTaskStatus, FeatureTaskUpdate, NewFeatureTask};
pub use f12e::{TaskModelChoice, TaskModelChoiceRecord};
pub use f12f::{NewFixTask, ReviewFixRecord, ReviewFixRef, ReviewFixStatus};
pub use f14c::{BlockedResumePlan, BlockedResumeReceipt, RepoTurnRef, TurnRecovery};
pub use human_tasks::{
    CreateHumanTaskReceipt, HumanTaskRecord, InboxFilter, NewHumanTask, RespondHumanTaskReceipt,
};
pub use models::{
    Feature, FeatureEvent, IntervalKind, NewFeature, NewRepository, NewWorkspace, PackageManager,
    RepoCommands, RepoStack, Repository, TimeInterval, UpdateRepository, UpdateWorkspace,
    Workspace, WorkspaceSummary, WorkspaceWithRepos, validate_env_file_name,
};
pub use project_knowledge::{MemoryStatus, ProjectMemory, ProjectNote};
pub use projects::{GENERAL_PROJECT_NAME, Project, ProjectUpdate};
pub use role_settings::{FeatureRoleAssignment, RoleSettingRecord};
pub use task_sizes::{PlanReviewRecord, TaskSizeRecord};
pub use team::{MAX_MODEL_CHAIN, ModelRefRecord, TeamAgentInput, TeamAgentRecord};
pub use threads::{TaskTarget, Thread};
pub use transition::{
    DomainTransitionReceipt, OrphanRecoveryRecord, StateTransition, TransitionReceipt,
};
pub use workspace_toml::{
    WORKSPACE_TOML_REL_PATH, WORKSPACE_TOML_VERSION, export_workspace_toml, parse_workspace_toml,
    read_workspace_toml, write_workspace_toml,
};
pub use worktrees::{FeatureWorktreeRecord, UpsertFeatureWorktree, WorktreeState};
