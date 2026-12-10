//! Kern app <-> kernd API.
//!
//! JSON-RPC 2.0 over WebSocket: requests with an id and a response, server
//! notifications, and topic subscriptions. This crate is the single source of
//! truth of the contract: the TypeScript types in `packages/protocol-ts` are
//! generated from it by `crates/protocol-gen`.
//!
//! It is a pure library: no IO and no runtime dependencies.

pub mod backlog;
pub mod chat;
pub mod diagnostics;
pub mod endpoint;
pub mod envelope;
pub mod error;
pub mod features;
pub mod incoming;
pub mod methods;
pub mod notifications;
pub mod project_knowledge;
pub mod projects;
pub mod providers;
pub mod repo_diff;
pub mod repo_files;
pub mod repo_git;
pub mod settings;
pub mod system;
pub mod tasks;
pub mod team;
pub mod terminal;
pub mod topic;
pub mod turns;
pub mod workflows;
pub mod workspaces;
pub mod worktrees;

pub use backlog::{
    AgentAdvice, Backlog, BacklogItem, BacklogKind, BacklogPhase, BacklogStage, BacklogZone,
    DeliveryMode, PlanAgentInfo, PlanEdit, PlanStepInfo, QueuedTask, StageDelivery, StageHead,
    StageModelCost, StagePr, StageTask, StepAdvice, ThreadBacklogApproveParams,
    ThreadBacklogMessageParams, ThreadBacklogMessageResult, ThreadBacklogResult,
    ThreadBacklogSaveParams, ThreadBacklogVersionsResult, ThreadDeliveryApproveParams,
    ThreadDeliveryRejectParams, ThreadPlanAdviseParams, ThreadPlanAgentParams,
    ThreadPlanAssignParams, ThreadPlanClassifyParams, ThreadPlanDeliveryParams,
    ThreadPlanRulesParams, ThreadPlanSaveWorkflowParams, ThreadWavesResult, Understanding,
    WorkflowRoute,
};
pub use chat::{
    AgentEventInfo, AgentFileChangeKindInfo, AgentRequestKindInfo, ChatAckResult,
    ChatArchiveParams, ChatChangesParams, ChatChangesResult, ChatCreateParams, ChatEventParams,
    ChatFileChange, ChatGetParams, ChatGetResult, ChatInterruptParams, ChatListParams,
    ChatListResult, ChatMessage, ChatMessageRole, ChatMessageState, ChatPermission,
    ChatRespondDecision, ChatRespondParams, ChatSendParams, ChatSendResult, ChatStatus,
    ChatSteerDelivery, ChatSteerParams, ChatSteerResult, ChatSummary, ChatUpdatedParams,
    PlanEntryInfo, PlanStatusInfo,
};
pub use diagnostics::{
    DiagnosticsExportResult, DiagnosticsFeatureCount, DiagnosticsParams, DiagnosticsProvider,
    DiagnosticsReport,
};
pub use endpoint::{AlreadyRunning, ENDPOINT_FILE_NAME, EXIT_ALREADY_RUNNING, EndpointFile};
pub use envelope::{
    ErrorResponse, JsonRpcVersion, Notification, Request, RequestId, SuccessResponse,
};
pub use error::{ErrorCode, RpcError};
pub use features::{
    AgentUsageInfo, AttachmentKindInfo, Brief, BriefAcceptanceCriterion, BriefAffectedRepo,
    BriefQuestion, BriefUseCase, BriefVersion, BrowserInstallResult, FeatureApplyWorkflowParams,
    FeatureAttachmentInput, FeatureBriefApproveParams, FeatureBriefMessageParams,
    FeatureBriefMessageResult, FeatureBriefParams, FeatureBriefVersionsResult, FeatureCancelParams,
    FeatureCreateParams, FeatureDeliveryInfo, FeatureDetail, FeatureDurationsInfo,
    FeatureEventKind, FeatureEventParams, FeatureFindingsParams, FeatureFindingsResult,
    FeatureIdParams, FeatureListParams, FeatureListResult, FeaturePlannedTasksResult,
    FeatureReasonParams, FeatureRejectCriterionParams, FeatureReport, FeatureReportParams,
    FeatureRequestChangeParams, FeatureRevisionParams, FeatureSetSizeParams,
    FeatureSetTaskModelParams, FeatureSetTaskModelResult, FeatureSizeInfo, FeatureStepInfo,
    FeatureSuggestWorkflowResult, FeatureSummary, FeatureTaskInfo,
    FeatureUpdateWorkflowDraftParams, FeatureUpdateWorkflowDraftResult, FeatureUpdatedParams,
    FeatureWorktreeInfo, FindingInfo, FindingObservationInfo, FindingResponseInfo, LimitWaitInfo,
    ModelFallbackInfo, RepairAttemptInfo, ReportCriterion, ReportPullRequest, ScopeRiskInfo,
    ScopeSizeInfo, StepExecutionStatus, StepTimeInfo, TaskSizeInfo, TaskStatusInfo, TaskUsageInfo,
    VerificationMethod, WorkSlotInfo, WorkflowAssignmentInfo, WorktreeStateInfo,
};
pub use incoming::{Incoming, classify};
pub use methods::{
    BrowserInstall, ChatArchive, ChatChanges, ChatCreate, ChatGet, ChatInterrupt, ChatList,
    ChatRespond, ChatSend, ChatSteer, ClientInfo, DiagnosticsExport, DiagnosticsGet, EmptyParams,
    FeatureApplyWorkflow, FeatureBrief, FeatureBriefApprove, FeatureBriefMessage,
    FeatureBriefVersions, FeatureCancel, FeatureCompleteAsIs, FeatureConfirmManual, FeatureCreate,
    FeatureFindings, FeatureGet, FeatureList, FeaturePause, FeaturePlannedTasks,
    FeatureRejectCriterion, FeatureReopen, FeatureReportMethod, FeatureRequestChange,
    FeatureResume, FeatureSetSize, FeatureSetTaskModel, FeatureStart, FeatureSuggestWorkflow,
    FeatureUpdateWorkflowDraft, FilesRead, FilesTree, GitDiff, Handshake, HandshakeParams,
    HandshakeResult, InboxList, Method, Ping, Pong, ProjectCreate, ProjectDelete, ProjectList,
    ProjectUpdate, ProtocolVersionMismatchData, ProvidersList, ProvidersRefresh, RepoAdd,
    RepoRemove, SettingsGet, SettingsQueueLimitsGet, SettingsQueueLimitsSet, SettingsUpdate,
    Subscribe, SubscriptionParams, SubscriptionResult, SystemActivity, SystemInfo,
    SystemInfoResult, TaskGet, TaskRespond, TerminalClose, TerminalList, TerminalOpen,
    TerminalRead, TerminalResize, TerminalWrite, ThreadBacklog, ThreadBacklogApprove,
    ThreadBacklogMessage, ThreadBacklogSave, ThreadBacklogVersions, ThreadBoard, ThreadCreate,
    ThreadCreateTask, ThreadDelete, ThreadDeliveryApprove, ThreadDeliveryGet, ThreadDeliveryReject,
    ThreadDeliveryVerify, ThreadList, ThreadMove, ThreadPlanAdvise, ThreadPlanClassify,
    ThreadPlanRules, ThreadPlanSaveWorkflow, ThreadWaves, Unsubscribe, WorkflowSaveTemplate,
    WorkflowTemplates, WorkflowValidate, WorkspaceCreate, WorkspaceDetect, WorkspaceGet,
    WorkspaceList, WorkspaceTestUsersList, WorkspaceTestUsersRemove, WorkspaceTestUsersSet,
    WorkspaceUpdate, WorktreesCleanup, WorktreesList,
};
pub use notifications::{
    ChatEvent, ChatUpdated, FeatureEvent, FeatureFinished, FeatureUpdated, LogLevel,
    NotificationSpec, ProvidersChanged, ServerNotification, SystemActivityChanged, SystemLog,
    SystemLogParams, TaskCreated, TaskResolved, TurnActivity, TurnIdle,
};
pub use project_knowledge::{
    ProjectContextSetParams, ProjectKnowledgeResult, ProjectMemoryAddParams,
    ProjectMemoryDecideParams, ProjectMemoryInfo, ProjectNoteIdParams, ProjectNoteInfo,
    ProjectNoteSaveParams,
};
pub use projects::{
    BoardAgentInfo, BoardCard, BoardColumnInfo, BoardResult, BoardWaitInfo, PlanWaiting,
    ProjectCreateParams, ProjectDeleteResult, ProjectIdParams, ProjectInfo, ProjectListParams,
    ProjectListResult, ProjectUpdateParams, ThreadCreateParams, ThreadCreateTaskParams,
    ThreadCreateTaskResult, ThreadDeleteParams, ThreadDeleteResult, ThreadIdParams, ThreadInfo,
    ThreadListParams, ThreadListResult, ThreadMoveParams,
};
pub use providers::{
    ProviderAuthState, ProviderCapabilitiesInfo, ProviderInfo, ProviderModelInfo,
    ProviderStatusNoteInfo, ProvidersChangedParams, ProvidersListResult, ProvidersRefreshResult,
};
pub use repo_diff::{DiffFileInfo, DiffFileStatus, DiffSource, GitDiffParams, GitDiffResult};
pub use repo_files::{
    FileContentKindInfo, FilesReadParams, FilesReadResult, FilesTreeParams, FilesTreeResult,
};
pub use repo_git::{
    RepoBranchesParams, RepoBranchesResult, RepoCloneParams, RepoSwitchBranchParams,
};
pub use settings::{
    QueueLimitValues, QueueLimitsResult, QueueLimitsSetParams, RolePermission, RoleSetting,
    SettingsGetParams, SettingsResult, SettingsUpdateParams,
};
pub use system::{
    ActivityFeatureSummary, SystemActivityChangedParams, SystemActivityResult,
    SystemFeatureFinishedParams,
};
pub use tasks::{
    FeatureStatus, HumanTaskItem, HumanTaskKind, HumanTaskOption, HumanTaskResponse,
    HumanTaskStatus, InboxListParams, InboxListResult, TaskCreatedParams, TaskGetParams,
    TaskResolvedParams, TaskRespondParams, TaskRespondResult,
};
pub use team::{
    ModelRef, ProjectAgentRulesResult, ProjectAgentRulesSetParams, TeamAgent,
    TeamDeleteAgentParams, TeamListParams, TeamResult, TeamRole, TeamSaveAgentParams,
};
pub use terminal::{
    TerminalChunk, TerminalCloseParams, TerminalListParams, TerminalListResult, TerminalOkResult,
    TerminalOpenParams, TerminalOpenResult, TerminalReadParams, TerminalReadResult,
    TerminalResizeParams, TerminalSessionInfo, TerminalSessionKind, TerminalSessionStatus,
    TerminalWriteParams,
};
pub use topic::{Topic, TopicError};
pub use turns::{TurnActivityParams, TurnIdleParams, TurnLiveState};
pub use workflows::{
    WorkflowIssue, WorkflowSaveTemplateParams, WorkflowStepKindInfo, WorkflowStepSummary,
    WorkflowSummary, WorkflowTemplateInfo, WorkflowTemplateSource, WorkflowTemplatesParams,
    WorkflowTemplatesResult, WorkflowValidateParams, WorkflowValidateResult,
};
pub use workspaces::{
    DetectedRepository, PackageManager, RepoAddParams, RepoCommands, RepoRemoveParams,
    RepoRemoveResult, RepoStack, RepositoryConfig, RepositoryInput, RepositoryUpdate,
    TestUserVariable, WorkspaceCreateParams, WorkspaceDetail, WorkspaceDetectParams,
    WorkspaceDetectResult, WorkspaceGetParams, WorkspaceListResult, WorkspaceSummary,
    WorkspaceTestUserNamesResult, WorkspaceTestUsersListParams, WorkspaceTestUsersRemoveParams,
    WorkspaceTestUsersSetParams, WorkspaceUpdateParams,
};
pub use worktrees::{WorktreeUsageInfo, WorktreesParams, WorktreesResult};

/// Version of the wire protocol. Client and server must match exactly.
/// Bump it on any incompatible change.
pub const PROTOCOL_VERSION: u32 = 1;
