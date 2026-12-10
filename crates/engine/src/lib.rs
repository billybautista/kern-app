//! Workflow YAML parsing/validation, step planning, feature execution engine
//! and built-in read-only Setter.

mod backlog_run;
pub mod brief_schema;
pub mod builtin_templates;
mod checkout_guard;
pub(crate) mod delegated;
pub mod engine_handle;
pub mod error;
pub mod events;
pub mod evidence;
pub mod feature_runner;
mod orchestrator;
mod plan_gate;
pub mod plan_schema;
pub(crate) mod plan_tasks;
mod port_leases;
mod pr_text;
mod pr_watch;
pub mod qa_session;
mod queue_settings;
mod review_evidence;
mod review_fix;
pub mod review_flow;
pub mod review_model;
pub mod role_assignments;
mod session_services;
pub mod setter;
pub mod setup_flow;
mod stage_delivery;
pub mod step_planner;
pub(crate) mod suggestion;
pub(crate) mod task_attempts;
pub(crate) mod task_flow;
pub(crate) mod task_models;
pub mod task_size;
mod team_workflow;
mod test_reruns;
pub mod test_session;
mod thread_backlog;
mod thread_board;
pub(crate) mod turn_recovery;
mod turn_watch;
pub(crate) mod usage_limits;
pub mod verification;
pub mod work_queue;
pub mod workflow_model;
pub mod workflow_parse;
mod workflow_proposal;
mod workflow_resolution;
pub mod workflow_validate;
pub(crate) mod workflow_yaml;
mod worktree_cleanup;
mod worktree_paths;
pub mod yaml_parser;

pub use brief_schema::{brief_json_schema, validate_brief_output};
pub use builtin_templates::{
    PROMPT_ARCHITECT_MD, PROMPT_DEFAULT_MD, PROMPT_DEVELOPER_MD, PROMPT_QA_MD, PROMPT_SETTER_MD,
    builtin_prompt, builtin_prompt_for, builtin_templates, find_builtin_template,
};
pub use engine_handle::{CrashHook, EngineConfig, EngineHandle};
pub use error::EngineError;
pub use events::{AgentTurnObserver, NoopAgentTurnObserver};
pub use events::{
    CrashPoint, DefaultKernStepRunner, EngineEvents, FailedCheck, FeatureNotification,
    KernStepContext, KernStepRepo, KernStepRunner, NoopEngineEvents, StepResult,
};
pub use evidence::{ManualPending, pending_manual_checks};
pub use qa_session::{
    PlaywrightQaRunner, QaCriterion, QaRunOutcome, QaRunRequest, QaRunner, restore_worktree,
    snapshot_worktree,
};
pub use role_assignments::read_only_builtin_roles;
pub use step_planner::{
    BudgetState, BudgetVerdict, ExecutionCursorView, failure_fingerprint, judge_budget,
    plan_execution_cursor, plan_failure_jump,
};
pub use step_planner::{
    PlannerDecision, RepoTurnDisposition, plan_after_failure, plan_next_step,
    post_brief_start_index, repo_turn_disposition, required_cycle_for_step,
};
pub use turn_watch::{TurnOwner, turn_activity_params, turn_idle_params};
pub use verification::ProductionKernStepRunner;
pub use workflow_model::{
    AgentDef, AgentPermission, ApprovalKind, Deliverable, FindingSeverity, KernStepKind, OnFailure,
    RescueSelection, RescueSelectionError, Step, StepKind, Workflow, WorkflowRepos,
    WorkflowValidationContext,
};
pub use workflow_parse::{LOCKED_GUARANTEE_KEYS, ParsedWorkflow, parse_workflow_yaml};
pub use workflow_validate::{parse_and_validate_workflow, validate_parsed_workflow};
pub use workflow_yaml::render_workflow_yaml;
pub use yaml_parser::{MarkedYaml, Span, YamlParseError, YamlScalar, YamlValue, parse_yaml};
