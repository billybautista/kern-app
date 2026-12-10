//! Requests: method names, params and results.

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;

use crate::backlog::{
    Backlog, StageDelivery, ThreadBacklogApproveParams, ThreadBacklogMessageParams,
    ThreadBacklogMessageResult, ThreadBacklogResult, ThreadBacklogSaveParams,
    ThreadBacklogVersionsResult, ThreadDeliveryApproveParams, ThreadDeliveryRejectParams,
    ThreadPlanAdviseParams, ThreadPlanClassifyParams, ThreadPlanRulesParams,
    ThreadPlanSaveWorkflowParams, ThreadWavesResult,
};
use crate::chat::{
    ChatAckResult, ChatArchiveParams, ChatChangesParams, ChatChangesResult, ChatCreateParams,
    ChatGetParams, ChatGetResult, ChatInterruptParams, ChatListParams, ChatListResult,
    ChatRespondParams, ChatSendParams, ChatSendResult, ChatSteerParams, ChatSteerResult,
    ChatSummary,
};
use crate::diagnostics::{DiagnosticsExportResult, DiagnosticsParams, DiagnosticsReport};
use crate::features::{
    BriefVersion, BrowserInstallResult, FeatureApplyWorkflowParams, FeatureBriefApproveParams,
    FeatureBriefMessageParams, FeatureBriefMessageResult, FeatureBriefParams,
    FeatureBriefVersionsResult, FeatureCancelParams, FeatureCreateParams, FeatureDetail,
    FeatureFindingsParams, FeatureFindingsResult, FeatureIdParams, FeatureListParams,
    FeatureListResult, FeatureReasonParams, FeatureRejectCriterionParams, FeatureReport,
    FeatureReportParams, FeatureRequestChangeParams, FeatureRevisionParams, FeatureSetSizeParams,
    FeatureSuggestWorkflowResult, FeatureUpdateWorkflowDraftParams,
    FeatureUpdateWorkflowDraftResult,
};
use crate::projects::{
    BoardResult, ProjectCreateParams, ProjectDeleteResult, ProjectIdParams, ProjectInfo,
    ProjectListParams, ProjectListResult, ProjectUpdateParams, ThreadCreateParams,
    ThreadCreateTaskParams, ThreadCreateTaskResult, ThreadDeleteParams, ThreadDeleteResult,
    ThreadIdParams, ThreadInfo, ThreadListParams, ThreadListResult, ThreadMoveParams,
};
use crate::providers::{ProvidersListResult, ProvidersRefreshResult};
use crate::tasks::{
    HumanTaskItem, InboxListParams, InboxListResult, TaskGetParams, TaskRespondParams,
    TaskRespondResult,
};
use crate::topic::Topic;
use crate::workflows::{
    WorkflowSaveTemplateParams, WorkflowTemplateInfo, WorkflowTemplatesParams,
    WorkflowTemplatesResult, WorkflowValidateParams, WorkflowValidateResult,
};
use crate::workspaces::{
    RepoAddParams, RepoRemoveParams, RepoRemoveResult, RepositoryConfig, WorkspaceCreateParams,
    WorkspaceDetail, WorkspaceDetectParams, WorkspaceDetectResult, WorkspaceGetParams,
    WorkspaceListResult, WorkspaceTestUserNamesResult, WorkspaceTestUsersListParams,
    WorkspaceTestUsersRemoveParams, WorkspaceTestUsersSetParams, WorkspaceUpdateParams,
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
pub const REPO_CLONE: &str = "repo.clone";
pub const REPO_BRANCHES: &str = "repo.branches";
pub const REPO_SWITCH_BRANCH: &str = "repo.switch_branch";
pub const INBOX_LIST: &str = "inbox.list";
pub const TASK_GET: &str = "task.get";
pub const TASK_RESPOND: &str = "task.respond";
pub const PROVIDERS_LIST: &str = "providers.list";
pub const PROVIDERS_REFRESH: &str = "providers.refresh";
pub const CHAT_CREATE: &str = "chat.create";
pub const CHAT_SEND: &str = "chat.send";
pub const CHAT_STEER: &str = "chat.steer";
pub const CHAT_INTERRUPT: &str = "chat.interrupt";
pub const CHAT_RESPOND: &str = "chat.respond";
pub const CHAT_LIST: &str = "chat.list";
pub const CHAT_GET: &str = "chat.get";
pub const CHAT_ARCHIVE: &str = "chat.archive";
pub const CHAT_CHANGES: &str = "chat.changes";
pub const WORKFLOW_TEMPLATES: &str = "workflow.templates";
pub const WORKFLOW_VALIDATE: &str = "workflow.validate";
pub const WORKFLOW_SAVE_TEMPLATE: &str = "workflow.save_template";
pub const FEATURE_CREATE: &str = "feature.create";
pub const FEATURE_APPLY_WORKFLOW: &str = "feature.apply_workflow";
pub const FEATURE_SUGGEST_WORKFLOW: &str = "feature.suggest_workflow";
pub const FEATURE_UPDATE_WORKFLOW_DRAFT: &str = "feature.update_workflow_draft";
pub const BROWSER_INSTALL: &str = "browser.install";
pub const WORKSPACE_TEST_USERS_SET: &str = "workspace.test_users.set";
pub const WORKSPACE_TEST_USERS_LIST: &str = "workspace.test_users.list";
pub const WORKSPACE_TEST_USERS_REMOVE: &str = "workspace.test_users.remove";
pub const FEATURE_START: &str = "feature.start";
pub const FEATURE_SET_SIZE: &str = "feature.set_size";
pub const FEATURE_PAUSE: &str = "feature.pause";
pub const FEATURE_RESUME: &str = "feature.resume";
pub const FEATURE_CANCEL: &str = "feature.cancel";
pub const FEATURE_GET: &str = "feature.get";
pub const FEATURE_LIST: &str = "feature.list";
pub const FEATURE_BRIEF: &str = "feature.brief";
pub const FEATURE_BRIEF_VERSIONS: &str = "feature.brief_versions";
pub const FEATURE_BRIEF_MESSAGE: &str = "feature.brief_message";
pub const FEATURE_BRIEF_APPROVE: &str = "feature.brief_approve";
pub const FEATURE_FINDINGS: &str = "feature.findings";
pub const FEATURE_REPORT: &str = "feature.report";
pub const FEATURE_CONFIRM_MANUAL: &str = "feature.confirm_manual";
pub const FEATURE_REJECT_CRITERION: &str = "feature.reject_criterion";
pub const FEATURE_REQUEST_CHANGE: &str = "feature.request_change";
pub const FEATURE_COMPLETE_AS_IS: &str = "feature.complete_as_is";
pub const FEATURE_REOPEN: &str = "feature.reopen";
pub const TERMINAL_OPEN: &str = "terminal.open";
pub const TERMINAL_LIST: &str = "terminal.list";
pub const TERMINAL_READ: &str = "terminal.read";
pub const TERMINAL_WRITE: &str = "terminal.write";
pub const TERMINAL_RESIZE: &str = "terminal.resize";
pub const TERMINAL_CLOSE: &str = "terminal.close";
pub const SYSTEM_ACTIVITY: &str = "system.activity";
pub const SETTINGS_GET: &str = "settings.get";
pub const SETTINGS_UPDATE: &str = "settings.update";
pub const FEATURE_SET_TASK_MODEL: &str = "feature.set_task_model";
pub const FEATURE_PLANNED_TASKS: &str = "feature.planned_tasks";
pub const SETTINGS_QUEUE_LIMITS_GET: &str = "settings.queue_limits.get";
pub const SETTINGS_QUEUE_LIMITS_SET: &str = "settings.queue_limits.set";
pub const DIAGNOSTICS_GET: &str = "diagnostics.get";
pub const DIAGNOSTICS_EXPORT: &str = "diagnostics.export";
pub const PROJECT_CREATE: &str = "project.create";
pub const PROJECT_LIST: &str = "project.list";
pub const PROJECT_UPDATE: &str = "project.update";
pub const PROJECT_DELETE: &str = "project.delete";
pub const PROJECT_KNOWLEDGE: &str = "project.knowledge";
pub const PROJECT_CONTEXT_SET: &str = "project.context.set";
pub const PROJECT_NOTE_SAVE: &str = "project.note.save";
pub const PROJECT_NOTE_DELETE: &str = "project.note.delete";
pub const PROJECT_MEMORY_ADD: &str = "project.memory.add";
pub const PROJECT_MEMORY_DECIDE: &str = "project.memory.decide";
pub const PROJECT_AGENT_RULES_GET: &str = "project.agent_rules.get";
pub const PROJECT_AGENT_RULES_SET: &str = "project.agent_rules.set";
pub const TEAM_LIST: &str = "team.list";
pub const TEAM_SAVE_AGENT: &str = "team.save_agent";
pub const TEAM_DELETE_AGENT: &str = "team.delete_agent";
pub const THREAD_CREATE: &str = "thread.create";
pub const THREAD_LIST: &str = "thread.list";
pub const THREAD_DELETE: &str = "thread.delete";
pub const THREAD_BOARD: &str = "thread.board";
pub const THREAD_BACKLOG: &str = "thread.backlog";
pub const THREAD_BACKLOG_SAVE: &str = "thread.backlog_save";
pub const THREAD_WAVES: &str = "thread.waves";
pub const THREAD_DELIVERY_GET: &str = "thread.delivery_get";
pub const THREAD_DELIVERY_VERIFY: &str = "thread.delivery_verify";
pub const THREAD_DELIVERY_APPROVE: &str = "thread.delivery_approve";
pub const THREAD_DELIVERY_REJECT: &str = "thread.delivery_reject";
pub const THREAD_BACKLOG_MESSAGE: &str = "thread.backlog_message";
pub const THREAD_BACKLOG_VERSIONS: &str = "thread.backlog_versions";
pub const THREAD_BACKLOG_APPROVE: &str = "thread.backlog_approve";
pub const THREAD_PLAN_CLASSIFY: &str = "thread.plan_classify";
pub const THREAD_PLAN_ADVISE: &str = "thread.plan_advise";
pub const THREAD_PLAN_RULES: &str = "thread.plan_rules";
pub const THREAD_PLAN_AGENT: &str = "thread.plan_agent";
pub const THREAD_PLAN_ASSIGN: &str = "thread.plan_assign";
pub const THREAD_PLAN_DELIVERY: &str = "thread.plan_delivery";
pub const THREAD_PLAN_SAVE_WORKFLOW: &str = "thread.plan_save_workflow";
pub const THREAD_MOVE: &str = "thread.move";
pub const THREAD_CREATE_TASK: &str = "thread.create_task";
pub const WORKTREES_LIST: &str = "worktrees.list";
pub const WORKTREES_CLEANUP: &str = "worktrees.cleanup";
pub const GIT_DIFF: &str = "git.diff";
pub const FILES_TREE: &str = "files.tree";
pub const FILES_READ: &str = "files.read";

/// Every request method name.
pub const ALL: [&str; 116] = [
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
    REPO_CLONE,
    REPO_BRANCHES,
    REPO_SWITCH_BRANCH,
    INBOX_LIST,
    TASK_GET,
    TASK_RESPOND,
    PROVIDERS_LIST,
    PROVIDERS_REFRESH,
    CHAT_CREATE,
    CHAT_SEND,
    CHAT_STEER,
    CHAT_INTERRUPT,
    CHAT_RESPOND,
    CHAT_LIST,
    CHAT_GET,
    CHAT_ARCHIVE,
    CHAT_CHANGES,
    WORKFLOW_TEMPLATES,
    WORKFLOW_VALIDATE,
    WORKFLOW_SAVE_TEMPLATE,
    FEATURE_CREATE,
    FEATURE_APPLY_WORKFLOW,
    FEATURE_SUGGEST_WORKFLOW,
    FEATURE_UPDATE_WORKFLOW_DRAFT,
    FEATURE_START,
    FEATURE_SET_SIZE,
    FEATURE_PAUSE,
    FEATURE_RESUME,
    FEATURE_CANCEL,
    FEATURE_GET,
    FEATURE_LIST,
    FEATURE_BRIEF,
    FEATURE_BRIEF_VERSIONS,
    FEATURE_BRIEF_MESSAGE,
    FEATURE_BRIEF_APPROVE,
    FEATURE_FINDINGS,
    FEATURE_REPORT,
    FEATURE_CONFIRM_MANUAL,
    FEATURE_REJECT_CRITERION,
    FEATURE_REQUEST_CHANGE,
    FEATURE_COMPLETE_AS_IS,
    FEATURE_REOPEN,
    TERMINAL_OPEN,
    TERMINAL_LIST,
    TERMINAL_READ,
    TERMINAL_WRITE,
    TERMINAL_RESIZE,
    TERMINAL_CLOSE,
    SYSTEM_ACTIVITY,
    SETTINGS_GET,
    SETTINGS_UPDATE,
    BROWSER_INSTALL,
    WORKSPACE_TEST_USERS_SET,
    WORKSPACE_TEST_USERS_LIST,
    WORKSPACE_TEST_USERS_REMOVE,
    DIAGNOSTICS_GET,
    DIAGNOSTICS_EXPORT,
    FEATURE_SET_TASK_MODEL,
    FEATURE_PLANNED_TASKS,
    SETTINGS_QUEUE_LIMITS_GET,
    SETTINGS_QUEUE_LIMITS_SET,
    PROJECT_CREATE,
    PROJECT_LIST,
    PROJECT_UPDATE,
    PROJECT_DELETE,
    PROJECT_KNOWLEDGE,
    PROJECT_CONTEXT_SET,
    PROJECT_NOTE_SAVE,
    PROJECT_NOTE_DELETE,
    PROJECT_MEMORY_ADD,
    PROJECT_MEMORY_DECIDE,
    PROJECT_AGENT_RULES_GET,
    PROJECT_AGENT_RULES_SET,
    TEAM_LIST,
    TEAM_SAVE_AGENT,
    TEAM_DELETE_AGENT,
    THREAD_CREATE,
    THREAD_LIST,
    THREAD_DELETE,
    THREAD_BOARD,
    THREAD_BACKLOG,
    THREAD_BACKLOG_SAVE,
    THREAD_WAVES,
    THREAD_DELIVERY_GET,
    THREAD_DELIVERY_VERIFY,
    THREAD_DELIVERY_APPROVE,
    THREAD_DELIVERY_REJECT,
    THREAD_BACKLOG_MESSAGE,
    THREAD_BACKLOG_VERSIONS,
    THREAD_BACKLOG_APPROVE,
    THREAD_PLAN_CLASSIFY,
    THREAD_PLAN_ADVISE,
    THREAD_PLAN_RULES,
    THREAD_PLAN_AGENT,
    THREAD_PLAN_ASSIGN,
    THREAD_PLAN_DELIVERY,
    THREAD_PLAN_SAVE_WORKFLOW,
    THREAD_MOVE,
    THREAD_CREATE_TASK,
    WORKTREES_LIST,
    WORKTREES_CLEANUP,
    GIT_DIFF,
    FILES_TREE,
    FILES_READ,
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
pub struct RepoClone;
pub struct RepoBranches;
pub struct RepoSwitchBranch;
pub struct InboxList;
pub struct TaskGet;
pub struct TaskRespond;
pub struct ProvidersList;
pub struct ProvidersRefresh;
pub struct ChatCreate;
pub struct ChatSend;
pub struct ChatSteer;
pub struct ChatInterrupt;
pub struct ChatRespond;
pub struct ChatList;
pub struct ChatGet;
pub struct ChatArchive;
pub struct ChatChanges;
pub struct WorkflowTemplates;
pub struct WorkflowValidate;
pub struct WorkflowSaveTemplate;
pub struct FeatureCreate;
pub struct FeatureApplyWorkflow;
pub struct FeatureSuggestWorkflow;
pub struct FeatureUpdateWorkflowDraft;
pub struct FeatureStart;
pub struct FeatureSetSize;
pub struct FeaturePause;
pub struct FeatureResume;
pub struct FeatureCancel;
pub struct FeatureGet;
pub struct FeatureList;
pub struct FeatureBrief;
pub struct FeatureBriefVersions;
pub struct FeatureBriefMessage;
pub struct FeatureBriefApprove;
pub struct FeatureFindings;
pub struct FeatureReportMethod;
pub struct FeatureConfirmManual;
pub struct FeatureRejectCriterion;
pub struct FeatureRequestChange;
pub struct FeatureCompleteAsIs;
pub struct FeatureReopen;
pub struct TerminalOpen;
pub struct TerminalList;
pub struct TerminalRead;
pub struct TerminalWrite;
pub struct TerminalResize;
pub struct TerminalClose;
pub struct SystemActivity;
pub struct SettingsGet;
pub struct SettingsUpdate;
pub struct BrowserInstall;
pub struct WorkspaceTestUsersSet;
pub struct WorkspaceTestUsersList;
pub struct WorkspaceTestUsersRemove;
pub struct FeatureSetTaskModel;
pub struct FeaturePlannedTasks;
pub struct SettingsQueueLimitsGet;
pub struct SettingsQueueLimitsSet;
pub struct DiagnosticsGet;
pub struct DiagnosticsExport;
pub struct ProjectCreate;
pub struct ProjectList;
pub struct ProjectUpdate;
pub struct ProjectDelete;
pub struct ProjectKnowledge;
pub struct ProjectContextSet;
pub struct ProjectNoteSave;
pub struct ProjectNoteDelete;
pub struct ProjectMemoryAdd;
pub struct ProjectMemoryDecide;
pub struct ProjectAgentRulesGet;
pub struct ProjectAgentRulesSet;
pub struct TeamList;
pub struct TeamSaveAgent;
pub struct TeamDeleteAgent;
pub struct ThreadCreate;
pub struct ThreadList;
pub struct ThreadDelete;
pub struct ThreadBoard;
pub struct ThreadBacklog;
pub struct ThreadBacklogSave;
pub struct ThreadWaves;
pub struct ThreadDeliveryGet;
pub struct ThreadDeliveryVerify;
pub struct ThreadDeliveryApprove;
pub struct ThreadDeliveryReject;
pub struct ThreadBacklogMessage;
pub struct ThreadBacklogVersions;
pub struct ThreadBacklogApprove;
pub struct ThreadPlanClassify;
pub struct ThreadPlanAdvise;
pub struct ThreadPlanRules;
pub struct ThreadPlanAgent;
pub struct ThreadPlanAssign;
pub struct ThreadPlanDelivery;
pub struct ThreadPlanSaveWorkflow;
pub struct ThreadMove;
pub struct ThreadCreateTask;
pub struct WorktreesList;
pub struct WorktreesCleanup;
pub struct GitDiff;
pub struct FilesTree;
pub struct FilesRead;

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

impl Method for RepoClone {
    const NAME: &'static str = REPO_CLONE;
    type Params = crate::repo_git::RepoCloneParams;
    type Result = RepositoryConfig;
}

impl Method for RepoBranches {
    const NAME: &'static str = REPO_BRANCHES;
    type Params = crate::repo_git::RepoBranchesParams;
    type Result = crate::repo_git::RepoBranchesResult;
}

impl Method for RepoSwitchBranch {
    const NAME: &'static str = REPO_SWITCH_BRANCH;
    type Params = crate::repo_git::RepoSwitchBranchParams;
    type Result = crate::repo_git::RepoBranchesResult;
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

impl Method for ChatCreate {
    const NAME: &'static str = CHAT_CREATE;
    type Params = ChatCreateParams;
    type Result = ChatSummary;
}

impl Method for ChatSend {
    const NAME: &'static str = CHAT_SEND;
    type Params = ChatSendParams;
    type Result = ChatSendResult;
}

impl Method for ChatSteer {
    const NAME: &'static str = CHAT_STEER;
    type Params = ChatSteerParams;
    type Result = ChatSteerResult;
}

impl Method for ChatInterrupt {
    const NAME: &'static str = CHAT_INTERRUPT;
    type Params = ChatInterruptParams;
    type Result = ChatAckResult;
}

impl Method for ChatRespond {
    const NAME: &'static str = CHAT_RESPOND;
    type Params = ChatRespondParams;
    type Result = ChatAckResult;
}

impl Method for ChatList {
    const NAME: &'static str = CHAT_LIST;
    type Params = ChatListParams;
    type Result = ChatListResult;
}

impl Method for ChatGet {
    const NAME: &'static str = CHAT_GET;
    type Params = ChatGetParams;
    type Result = ChatGetResult;
}

impl Method for ChatArchive {
    const NAME: &'static str = CHAT_ARCHIVE;
    type Params = ChatArchiveParams;
    type Result = ChatSummary;
}

impl Method for ChatChanges {
    const NAME: &'static str = CHAT_CHANGES;
    type Params = ChatChangesParams;
    type Result = ChatChangesResult;
}

impl Method for WorkflowTemplates {
    const NAME: &'static str = WORKFLOW_TEMPLATES;
    type Params = WorkflowTemplatesParams;
    type Result = WorkflowTemplatesResult;
}

impl Method for WorkflowValidate {
    const NAME: &'static str = WORKFLOW_VALIDATE;
    type Params = WorkflowValidateParams;
    type Result = WorkflowValidateResult;
}

impl Method for WorkflowSaveTemplate {
    const NAME: &'static str = WORKFLOW_SAVE_TEMPLATE;
    type Params = WorkflowSaveTemplateParams;
    type Result = WorkflowTemplateInfo;
}

impl Method for FeatureCreate {
    const NAME: &'static str = FEATURE_CREATE;
    type Params = FeatureCreateParams;
    type Result = FeatureDetail;
}

impl Method for FeatureApplyWorkflow {
    const NAME: &'static str = FEATURE_APPLY_WORKFLOW;
    type Params = FeatureApplyWorkflowParams;
    type Result = FeatureDetail;
}

impl Method for FeatureSuggestWorkflow {
    const NAME: &'static str = FEATURE_SUGGEST_WORKFLOW;
    type Params = FeatureIdParams;
    type Result = FeatureSuggestWorkflowResult;
}

impl Method for FeatureUpdateWorkflowDraft {
    const NAME: &'static str = FEATURE_UPDATE_WORKFLOW_DRAFT;
    type Params = FeatureUpdateWorkflowDraftParams;
    type Result = FeatureUpdateWorkflowDraftResult;
}

impl Method for FeatureStart {
    const NAME: &'static str = FEATURE_START;
    type Params = FeatureIdParams;
    type Result = FeatureDetail;
}

impl Method for FeatureSetSize {
    const NAME: &'static str = FEATURE_SET_SIZE;
    type Params = FeatureSetSizeParams;
    type Result = FeatureDetail;
}

impl Method for FeaturePause {
    const NAME: &'static str = FEATURE_PAUSE;
    type Params = FeatureIdParams;
    type Result = FeatureDetail;
}

impl Method for FeatureResume {
    const NAME: &'static str = FEATURE_RESUME;
    type Params = FeatureIdParams;
    type Result = FeatureDetail;
}

impl Method for FeatureCancel {
    const NAME: &'static str = FEATURE_CANCEL;
    type Params = FeatureCancelParams;
    type Result = FeatureDetail;
}

impl Method for FeatureGet {
    const NAME: &'static str = FEATURE_GET;
    type Params = FeatureIdParams;
    type Result = FeatureDetail;
}

impl Method for FeatureList {
    const NAME: &'static str = FEATURE_LIST;
    type Params = FeatureListParams;
    type Result = FeatureListResult;
}

impl Method for FeatureBrief {
    const NAME: &'static str = FEATURE_BRIEF;
    type Params = FeatureBriefParams;
    type Result = BriefVersion;
}

impl Method for FeatureBriefVersions {
    const NAME: &'static str = FEATURE_BRIEF_VERSIONS;
    type Params = FeatureIdParams;
    type Result = FeatureBriefVersionsResult;
}

impl Method for FeatureBriefMessage {
    const NAME: &'static str = FEATURE_BRIEF_MESSAGE;
    type Params = FeatureBriefMessageParams;
    type Result = FeatureBriefMessageResult;
}

impl Method for FeatureBriefApprove {
    const NAME: &'static str = FEATURE_BRIEF_APPROVE;
    type Params = FeatureBriefApproveParams;
    type Result = BriefVersion;
}

impl Method for FeatureFindings {
    const NAME: &'static str = FEATURE_FINDINGS;
    type Params = FeatureFindingsParams;
    type Result = FeatureFindingsResult;
}

impl Method for FeatureReportMethod {
    const NAME: &'static str = FEATURE_REPORT;
    type Params = FeatureReportParams;
    type Result = FeatureReport;
}

impl Method for FeatureConfirmManual {
    const NAME: &'static str = FEATURE_CONFIRM_MANUAL;
    type Params = FeatureRevisionParams;
    type Result = FeatureDetail;
}

impl Method for FeatureRejectCriterion {
    const NAME: &'static str = FEATURE_REJECT_CRITERION;
    type Params = FeatureRejectCriterionParams;
    type Result = FeatureDetail;
}

impl Method for FeatureRequestChange {
    const NAME: &'static str = FEATURE_REQUEST_CHANGE;
    type Params = FeatureRequestChangeParams;
    type Result = FeatureDetail;
}

impl Method for FeatureCompleteAsIs {
    const NAME: &'static str = FEATURE_COMPLETE_AS_IS;
    type Params = FeatureReasonParams;
    type Result = FeatureDetail;
}

impl Method for FeatureReopen {
    const NAME: &'static str = FEATURE_REOPEN;
    type Params = FeatureReasonParams;
    type Result = FeatureDetail;
}

impl Method for TerminalOpen {
    const NAME: &'static str = TERMINAL_OPEN;
    type Params = crate::terminal::TerminalOpenParams;
    type Result = crate::terminal::TerminalOpenResult;
}

impl Method for TerminalList {
    const NAME: &'static str = TERMINAL_LIST;
    type Params = crate::terminal::TerminalListParams;
    type Result = crate::terminal::TerminalListResult;
}

impl Method for TerminalRead {
    const NAME: &'static str = TERMINAL_READ;
    type Params = crate::terminal::TerminalReadParams;
    type Result = crate::terminal::TerminalReadResult;
}

impl Method for TerminalWrite {
    const NAME: &'static str = TERMINAL_WRITE;
    type Params = crate::terminal::TerminalWriteParams;
    type Result = crate::terminal::TerminalOkResult;
}

impl Method for TerminalResize {
    const NAME: &'static str = TERMINAL_RESIZE;
    type Params = crate::terminal::TerminalResizeParams;
    type Result = crate::terminal::TerminalOkResult;
}

impl Method for TerminalClose {
    const NAME: &'static str = TERMINAL_CLOSE;
    type Params = crate::terminal::TerminalCloseParams;
    type Result = crate::terminal::TerminalOkResult;
}

impl Method for SystemActivity {
    const NAME: &'static str = SYSTEM_ACTIVITY;
    type Params = EmptyParams;
    type Result = crate::system::SystemActivityResult;
}

impl Method for SettingsGet {
    const NAME: &'static str = SETTINGS_GET;
    type Params = crate::settings::SettingsGetParams;
    type Result = crate::settings::SettingsResult;
}

impl Method for SettingsUpdate {
    const NAME: &'static str = SETTINGS_UPDATE;
    type Params = crate::settings::SettingsUpdateParams;
    type Result = crate::settings::SettingsResult;
}

impl Method for BrowserInstall {
    const NAME: &'static str = BROWSER_INSTALL;
    type Params = EmptyParams;
    type Result = BrowserInstallResult;
}

impl Method for WorkspaceTestUsersSet {
    const NAME: &'static str = WORKSPACE_TEST_USERS_SET;
    type Params = WorkspaceTestUsersSetParams;
    type Result = WorkspaceTestUserNamesResult;
}

impl Method for WorkspaceTestUsersList {
    const NAME: &'static str = WORKSPACE_TEST_USERS_LIST;
    type Params = WorkspaceTestUsersListParams;
    type Result = WorkspaceTestUserNamesResult;
}

impl Method for WorkspaceTestUsersRemove {
    const NAME: &'static str = WORKSPACE_TEST_USERS_REMOVE;
    type Params = WorkspaceTestUsersRemoveParams;
    type Result = WorkspaceTestUserNamesResult;
}

impl Method for FeatureSetTaskModel {
    const NAME: &'static str = FEATURE_SET_TASK_MODEL;
    type Params = crate::features::FeatureSetTaskModelParams;
    type Result = crate::features::FeatureSetTaskModelResult;
}

impl Method for FeaturePlannedTasks {
    const NAME: &'static str = FEATURE_PLANNED_TASKS;
    type Params = FeatureIdParams;
    type Result = crate::features::FeaturePlannedTasksResult;
}

impl Method for SettingsQueueLimitsGet {
    const NAME: &'static str = SETTINGS_QUEUE_LIMITS_GET;
    type Params = EmptyParams;
    type Result = crate::settings::QueueLimitsResult;
}

impl Method for SettingsQueueLimitsSet {
    const NAME: &'static str = SETTINGS_QUEUE_LIMITS_SET;
    type Params = crate::settings::QueueLimitsSetParams;
    type Result = crate::settings::QueueLimitsResult;
}

impl Method for WorktreesList {
    const NAME: &'static str = WORKTREES_LIST;
    type Params = crate::worktrees::WorktreesParams;
    type Result = crate::worktrees::WorktreesResult;
}

impl Method for GitDiff {
    const NAME: &'static str = GIT_DIFF;
    type Params = crate::repo_diff::GitDiffParams;
    type Result = crate::repo_diff::GitDiffResult;
}

impl Method for FilesTree {
    const NAME: &'static str = FILES_TREE;
    type Params = crate::repo_files::FilesTreeParams;
    type Result = crate::repo_files::FilesTreeResult;
}

impl Method for FilesRead {
    const NAME: &'static str = FILES_READ;
    type Params = crate::repo_files::FilesReadParams;
    type Result = crate::repo_files::FilesReadResult;
}

impl Method for WorktreesCleanup {
    const NAME: &'static str = WORKTREES_CLEANUP;
    type Params = crate::worktrees::WorktreesParams;
    type Result = crate::worktrees::WorktreesResult;
}

impl Method for DiagnosticsGet {
    const NAME: &'static str = DIAGNOSTICS_GET;
    type Params = DiagnosticsParams;
    type Result = DiagnosticsReport;
}

impl Method for DiagnosticsExport {
    const NAME: &'static str = DIAGNOSTICS_EXPORT;
    type Params = DiagnosticsParams;
    type Result = DiagnosticsExportResult;
}

impl Method for ProjectCreate {
    const NAME: &'static str = PROJECT_CREATE;
    type Params = ProjectCreateParams;
    type Result = ProjectInfo;
}

impl Method for ProjectList {
    const NAME: &'static str = PROJECT_LIST;
    type Params = ProjectListParams;
    type Result = ProjectListResult;
}

impl Method for ProjectUpdate {
    const NAME: &'static str = PROJECT_UPDATE;
    type Params = ProjectUpdateParams;
    type Result = ProjectInfo;
}

impl Method for ProjectDelete {
    const NAME: &'static str = PROJECT_DELETE;
    type Params = ProjectIdParams;
    type Result = ProjectDeleteResult;
}

impl Method for ProjectKnowledge {
    const NAME: &'static str = PROJECT_KNOWLEDGE;
    type Params = ProjectIdParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectContextSet {
    const NAME: &'static str = PROJECT_CONTEXT_SET;
    type Params = crate::project_knowledge::ProjectContextSetParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectNoteSave {
    const NAME: &'static str = PROJECT_NOTE_SAVE;
    type Params = crate::project_knowledge::ProjectNoteSaveParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectNoteDelete {
    const NAME: &'static str = PROJECT_NOTE_DELETE;
    type Params = crate::project_knowledge::ProjectNoteIdParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectMemoryAdd {
    const NAME: &'static str = PROJECT_MEMORY_ADD;
    type Params = crate::project_knowledge::ProjectMemoryAddParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectMemoryDecide {
    const NAME: &'static str = PROJECT_MEMORY_DECIDE;
    type Params = crate::project_knowledge::ProjectMemoryDecideParams;
    type Result = crate::project_knowledge::ProjectKnowledgeResult;
}

impl Method for ProjectAgentRulesGet {
    const NAME: &'static str = PROJECT_AGENT_RULES_GET;
    type Params = ProjectIdParams;
    type Result = crate::team::ProjectAgentRulesResult;
}

impl Method for ProjectAgentRulesSet {
    const NAME: &'static str = PROJECT_AGENT_RULES_SET;
    type Params = crate::team::ProjectAgentRulesSetParams;
    type Result = crate::team::ProjectAgentRulesResult;
}

impl Method for TeamList {
    const NAME: &'static str = TEAM_LIST;
    type Params = crate::team::TeamListParams;
    type Result = crate::team::TeamResult;
}

impl Method for TeamSaveAgent {
    const NAME: &'static str = TEAM_SAVE_AGENT;
    type Params = crate::team::TeamSaveAgentParams;
    type Result = crate::team::TeamResult;
}

impl Method for TeamDeleteAgent {
    const NAME: &'static str = TEAM_DELETE_AGENT;
    type Params = crate::team::TeamDeleteAgentParams;
    type Result = crate::team::TeamResult;
}

impl Method for ThreadCreate {
    const NAME: &'static str = THREAD_CREATE;
    type Params = ThreadCreateParams;
    type Result = ThreadInfo;
}

impl Method for ThreadList {
    const NAME: &'static str = THREAD_LIST;
    type Params = ThreadListParams;
    type Result = ThreadListResult;
}

impl Method for ThreadDelete {
    const NAME: &'static str = THREAD_DELETE;
    type Params = ThreadDeleteParams;
    type Result = ThreadDeleteResult;
}

impl Method for ThreadBoard {
    const NAME: &'static str = THREAD_BOARD;
    type Params = ThreadIdParams;
    type Result = BoardResult;
}

impl Method for ThreadBacklog {
    const NAME: &'static str = THREAD_BACKLOG;
    type Params = ThreadIdParams;
    type Result = ThreadBacklogResult;
}

impl Method for ThreadBacklogSave {
    const NAME: &'static str = THREAD_BACKLOG_SAVE;
    type Params = ThreadBacklogSaveParams;
    type Result = Backlog;
}

impl Method for ThreadWaves {
    const NAME: &'static str = THREAD_WAVES;
    type Params = ThreadIdParams;
    type Result = ThreadWavesResult;
}

impl Method for ThreadBacklogMessage {
    const NAME: &'static str = THREAD_BACKLOG_MESSAGE;
    type Params = ThreadBacklogMessageParams;
    type Result = ThreadBacklogMessageResult;
}

impl Method for ThreadBacklogVersions {
    const NAME: &'static str = THREAD_BACKLOG_VERSIONS;
    type Params = ThreadIdParams;
    type Result = ThreadBacklogVersionsResult;
}

impl Method for ThreadPlanClassify {
    const NAME: &'static str = THREAD_PLAN_CLASSIFY;
    type Params = ThreadPlanClassifyParams;
    type Result = Backlog;
}

impl Method for ThreadPlanAdvise {
    const NAME: &'static str = THREAD_PLAN_ADVISE;
    type Params = ThreadPlanAdviseParams;
    type Result = Backlog;
}

impl Method for ThreadPlanRules {
    const NAME: &'static str = THREAD_PLAN_RULES;
    type Params = ThreadPlanRulesParams;
    type Result = Backlog;
}

impl Method for ThreadPlanAgent {
    const NAME: &'static str = THREAD_PLAN_AGENT;
    type Params = crate::backlog::ThreadPlanAgentParams;
    type Result = Backlog;
}

impl Method for ThreadPlanAssign {
    const NAME: &'static str = THREAD_PLAN_ASSIGN;
    type Params = crate::backlog::ThreadPlanAssignParams;
    type Result = Backlog;
}

impl Method for ThreadPlanDelivery {
    const NAME: &'static str = THREAD_PLAN_DELIVERY;
    type Params = crate::backlog::ThreadPlanDeliveryParams;
    type Result = Backlog;
}

impl Method for ThreadPlanSaveWorkflow {
    const NAME: &'static str = THREAD_PLAN_SAVE_WORKFLOW;
    type Params = ThreadPlanSaveWorkflowParams;
    type Result = Backlog;
}

impl Method for ThreadBacklogApprove {
    const NAME: &'static str = THREAD_BACKLOG_APPROVE;
    type Params = ThreadBacklogApproveParams;
    type Result = Backlog;
}

impl Method for ThreadDeliveryGet {
    const NAME: &'static str = THREAD_DELIVERY_GET;
    type Params = ThreadIdParams;
    type Result = StageDelivery;
}

impl Method for ThreadDeliveryVerify {
    const NAME: &'static str = THREAD_DELIVERY_VERIFY;
    type Params = ThreadIdParams;
    type Result = StageDelivery;
}

impl Method for ThreadDeliveryApprove {
    const NAME: &'static str = THREAD_DELIVERY_APPROVE;
    type Params = ThreadDeliveryApproveParams;
    type Result = StageDelivery;
}

impl Method for ThreadDeliveryReject {
    const NAME: &'static str = THREAD_DELIVERY_REJECT;
    type Params = ThreadDeliveryRejectParams;
    type Result = StageDelivery;
}

impl Method for ThreadMove {
    const NAME: &'static str = THREAD_MOVE;
    type Params = ThreadMoveParams;
    type Result = ThreadInfo;
}

impl Method for ThreadCreateTask {
    const NAME: &'static str = THREAD_CREATE_TASK;
    type Params = ThreadCreateTaskParams;
    type Result = ThreadCreateTaskResult;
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
