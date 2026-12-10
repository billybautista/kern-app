//! Engine event sink, pluggable `KernStepRunner` trait and crash-injection hooks.

use std::path::PathBuf;

use agents::BoxFuture;
use protocol::{
    FeatureEventParams, FeatureStatus, FeatureSummary, HumanTaskItem, TurnActivityParams,
    TurnIdleParams,
};
use serde_json::Value;

use crate::workflow_model::KernStepKind;

/// Notifications emitted by the engine for `kernd` to broadcast on `EventBus`.
#[derive(Debug, Clone)]
pub enum FeatureNotification {
    FeatureEvent(FeatureEventParams),
    /// Clock of a running agent turn. Never persisted.
    TurnActivity(TurnActivityParams),
    TurnIdle(TurnIdleParams),
    FeatureUpdated(FeatureSummary),
    /// The plan of a session was proposed, changed or confirmed. Carries no data:
    /// whoever lists the sessions asks again.
    ThreadPlanChanged,
    TaskCreated(HumanTaskItem),
    TaskResolved {
        task: HumanTaskItem,
        feature_status: FeatureStatus,
        remaining_pending_tasks: u32,
    },
    /// The plan of a session with a chat came out as one task: the chat does it
    /// itself, in the checkout, as if it had classified it as one task.
    SoloTaskForChat {
        chat_id: String,
        task: String,
    },
}

/// Sink implemented by `kernd` over `EventBus` (and by test spies).
pub trait EngineEvents: Send + Sync {
    fn publish(&self, notification: FeatureNotification);
}

/// No-op event sink used in tests that don't inspect notifications.
#[derive(Debug, Default)]
pub struct NoopEngineEvents;

impl EngineEvents for NoopEngineEvents {
    fn publish(&self, _notification: FeatureNotification) {}
}

/// Signals the start and end of a Setter or executor agent turn.
///
/// `kernd` combines these with the feature status to decide whether sleep
/// assertion should stay on. The observer must return quickly; process
/// waiting belongs on the caller's own worker.
pub trait AgentTurnObserver: Send + Sync {
    fn agent_turn_started(&self, feature_id: &str);
    fn agent_turn_finished(&self, feature_id: &str);
}

/// Observer used when nothing is tracking agent turns.
#[derive(Debug, Default)]
pub struct NoopAgentTurnObserver;

impl AgentTurnObserver for NoopAgentTurnObserver {
    fn agent_turn_started(&self, _feature_id: &str) {}
    fn agent_turn_finished(&self, _feature_id: &str) {}
}

/// Repository context passed to a [`KernStepRunner`].
#[derive(Debug, Clone)]
pub struct KernStepRepo {
    pub repo_id: String,
    pub repo_name: String,
    pub worktree_path: PathBuf,
    pub branch: String,
    pub base_branch: String,
}

/// One check or suite of one repository that failed in an earlier run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    pub repo_id: String,
    /// `lint`, `test`, `e2e`, `browser`, … or the criterion (`AC-1`) of a browser case.
    pub check: String,
}

impl FailedCheck {
    pub fn is_criterion(&self) -> bool {
        self.check
            .strip_prefix("AC-")
            .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
    }
}

/// Execution context for deterministic `kern:` verification steps.
#[derive(Debug, Clone, Default)]
pub struct KernStepContext {
    pub feature_id: String,
    pub step_id: String,
    pub cycle: u32,
    pub repos: Vec<KernStepRepo>,
    /// Run only this, after a fix. Empty runs everything.
    pub only: Vec<FailedCheck>,
    /// The running services of the feature, shared with its other test steps.
    pub session: crate::test_session::TestSession,
}

impl KernStepContext {
    /// Whether anything of this repository has to run.
    pub fn includes_repo(&self, repo_id: &str) -> bool {
        self.only.is_empty() || self.only.iter().any(|item| item.repo_id == repo_id)
    }

    /// Whether this check of the repository has to run.
    pub fn includes_check(&self, repo_id: &str, check: &str) -> bool {
        self.only.is_empty()
            || self
                .only
                .iter()
                .any(|item| item.repo_id == repo_id && item.check == check)
    }
}

/// Outcome returned by [`KernStepRunner::run`].
#[derive(Debug, Clone, PartialEq)]
pub enum StepResult {
    Passed {
        output: Option<Value>,
    },
    Failed {
        findings: Vec<String>,
    },
    Blocked {
        reason: String,
    },
    /// The run would start services and still needs a one-time permission.
    NeedsServicePermission {
        host: String,
    },
}

/// Pluggable runner for verification steps (`checks`, `functional_tests`, `browser_tests`).
///
/// The real verification implementation arrives in F-12; in F-11 production uses
/// [`DefaultKernStepRunner`], while tests inject deterministic runners.
pub trait KernStepRunner: Send + Sync {
    fn run(&self, ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult>;
}

/// Production default runner for F-11 until F-12 wires real verification checks.
#[derive(Debug, Default)]
pub struct DefaultKernStepRunner;

impl KernStepRunner for DefaultKernStepRunner {
    fn run(&self, _ctx: KernStepContext, kind: KernStepKind) -> BoxFuture<'_, StepResult> {
        Box::pin(async move {
            StepResult::Blocked {
                reason: format!(
                    "El paso 'kern: {}' no está disponible todavía (se implementa en F-12).",
                    kind.as_str()
                ),
            }
        })
    }
}

/// Injectable crash points for deterministic restart/recovery tests (AC-10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashPoint {
    /// Simulates a crash mid-agent turn after the turn ran but before the checkout
    /// guard diff or `output_json` is persisted.
    MidAgentTurnBeforeCheckoutGuard {
        step_id: String,
        cycle: u32,
    },
    AfterAgentTurnBeforeCheckpoint {
        step_id: String,
        cycle: u32,
    },
    AfterApprovalTaskCreated {
        step_id: String,
    },
    AfterCommitAndPushBeforePr {
        step_id: String,
    },
    /// One repo turn is durable and the next repo has not started.
    AfterRepoTurnPersisted {
        step_id: String,
        cycle: u32,
        repo_id: String,
    },
    /// A task is durable as done and the next one has not started.
    AfterTaskDone {
        step_id: String,
        cycle: u32,
        repo_id: String,
        task_id: String,
    },
    /// The step failed in memory and the failure decision is not committed yet.
    BeforeFailureDecision {
        step_id: String,
        cycle: u32,
    },
    /// The failure row and its jump or block are durable.
    AfterFailureDecision {
        step_id: String,
        cycle: u32,
    },
    /// A Setter adjustment is durable and the follow-up provider call has not started.
    BeforeSetterFollowupTurn,
    /// A repair attempt cursor is durable and its keyed step has been checkpointed.
    AfterRepairAttemptCheckpoint {
        execution_key: String,
    },
    /// No confirmation intent has been written yet.
    BeforeManualConfirmationIntent,
    /// The confirmation intent and every pending edit are durable.
    AfterManualConfirmationIntent,
    /// All notice edits are durable, but the task and checklist are still open.
    BeforeManualConfirmationFinalized,
    /// The complete decision is durable and the waiting runner has not been notified.
    AfterManualConfirmationFinalized,
    /// The do-not-merge notice of one pull request was edited and the next is still pending.
    AfterPrNoticeEdited {
        repo_id: String,
    },
}
