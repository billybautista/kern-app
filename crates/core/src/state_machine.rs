//! Pure two-dimensional feature lifecycle state machine.
//!
//! A feature's lifecycle is modeled by two orthogonal dimensions:
//! 1. `current_step`: the dynamic workflow step name supplied by the applied workflow.
//! 2. `status`: one of the 8 formal lifecycle states (`running`, `waiting_for_user`,
//!    `paused`, `blocked`, `interrupted`, `completed`, `failed`, `cancelled`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::clock::IntervalKind;

/// Lifecycle status of a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureStatus {
    Running,
    WaitingForUser,
    Paused,
    Blocked,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
}

impl FeatureStatus {
    pub const ALL: [FeatureStatus; 8] = [
        FeatureStatus::Running,
        FeatureStatus::WaitingForUser,
        FeatureStatus::Paused,
        FeatureStatus::Blocked,
        FeatureStatus::Interrupted,
        FeatureStatus::Completed,
        FeatureStatus::Failed,
        FeatureStatus::Cancelled,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            FeatureStatus::Running => "running",
            FeatureStatus::WaitingForUser => "waiting_for_user",
            FeatureStatus::Paused => "paused",
            FeatureStatus::Blocked => "blocked",
            FeatureStatus::Interrupted => "interrupted",
            FeatureStatus::Completed => "completed",
            FeatureStatus::Failed => "failed",
            FeatureStatus::Cancelled => "cancelled",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            FeatureStatus::Completed | FeatureStatus::Failed | FeatureStatus::Cancelled
        )
    }

    /// Maps a non-terminal status to its corresponding clock [`IntervalKind`],
    /// or `None` for terminal statuses.
    pub const fn interval_kind(self) -> Option<IntervalKind> {
        match self {
            FeatureStatus::Running => Some(IntervalKind::Active),
            FeatureStatus::WaitingForUser => Some(IntervalKind::HumanWait),
            FeatureStatus::Paused => Some(IntervalKind::ManualPause),
            FeatureStatus::Blocked => Some(IntervalKind::TechBlocked),
            FeatureStatus::Interrupted => Some(IntervalKind::Interrupted),
            FeatureStatus::Completed | FeatureStatus::Failed | FeatureStatus::Cancelled => None,
        }
    }
}

impl fmt::Display for FeatureStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FeatureStatus {
    type Err = TransitionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "running" => Ok(FeatureStatus::Running),
            "waiting_for_user" => Ok(FeatureStatus::WaitingForUser),
            "paused" => Ok(FeatureStatus::Paused),
            "blocked" => Ok(FeatureStatus::Blocked),
            "interrupted" => Ok(FeatureStatus::Interrupted),
            "completed" => Ok(FeatureStatus::Completed),
            "failed" => Ok(FeatureStatus::Failed),
            "cancelled" => Ok(FeatureStatus::Cancelled),
            other => Err(TransitionError::UnknownStatus(other.to_owned())),
        }
    }
}

/// Complete domain state evaluated by [`transition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureState {
    pub status: FeatureStatus,
    pub current_step: Option<String>,
    pub pending_human_tasks: u32,
}

impl FeatureState {
    pub fn running(step: impl Into<String>) -> Self {
        Self {
            status: FeatureStatus::Running,
            current_step: Some(step.into()),
            pending_human_tasks: 0,
        }
    }
}

/// Commands that mutate a feature's lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FeatureCommand {
    AdvanceStep {
        step: String,
    },
    OpenHumanTask {
        task_id: String,
    },
    ResolveHumanTask {
        task_id: String,
    },
    Pause,
    Resume,
    Block {
        reason: String,
    },
    Unblock,
    Interrupt {
        reason: String,
    },
    Complete,
    Fail {
        reason: String,
    },
    Cancel {
        reason: Option<String>,
    },
    /// Reopens a completed feature and returns it to development on `step`.
    Reopen {
        step: String,
        reason: String,
    },
}

impl FeatureCommand {
    pub const fn name(&self) -> &'static str {
        match self {
            FeatureCommand::AdvanceStep { .. } => "advance_step",
            FeatureCommand::OpenHumanTask { .. } => "open_human_task",
            FeatureCommand::ResolveHumanTask { .. } => "resolve_human_task",
            FeatureCommand::Pause => "pause",
            FeatureCommand::Resume => "resume",
            FeatureCommand::Block { .. } => "block",
            FeatureCommand::Unblock => "unblock",
            FeatureCommand::Interrupt { .. } => "interrupt",
            FeatureCommand::Complete => "complete",
            FeatureCommand::Fail { .. } => "fail",
            FeatureCommand::Cancel { .. } => "cancel",
            FeatureCommand::Reopen { .. } => "reopen",
        }
    }
}

/// Clock interval directive emitted alongside a valid transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "kind", rename_all = "snake_case")]
pub enum IntervalAction {
    /// Leave the currently open interval untouched.
    Keep,
    /// Close the currently open interval and open a new one of the given kind.
    Switch(IntervalKind),
    /// Close the currently open interval without opening a replacement (terminal).
    Close,
}

/// Domain events produced by a valid transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FeatureDomainEvent {
    StepChanged {
        from: Option<String>,
        to: String,
    },
    StatusChanged {
        from: FeatureStatus,
        to: FeatureStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    HumanTaskOpened {
        task_id: String,
        pending_count: u32,
    },
    HumanTaskResolved {
        task_id: String,
        remaining_pending: u32,
    },
}

impl FeatureDomainEvent {
    pub const fn event_kind(&self) -> &'static str {
        match self {
            FeatureDomainEvent::StepChanged { .. } => "step_changed",
            FeatureDomainEvent::StatusChanged { .. } => "status_changed",
            FeatureDomainEvent::HumanTaskOpened { .. } => "human_task_opened",
            FeatureDomainEvent::HumanTaskResolved { .. } => "human_task_resolved",
        }
    }
}

/// Result of a valid call to [`transition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionOutcome {
    pub next_state: FeatureState,
    pub events: Vec<FeatureDomainEvent>,
    pub interval_action: IntervalAction,
}

/// Errors returned when a command is invalid for the current [`FeatureState`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransitionError {
    #[error("feature is in terminal status '{status}' and cannot accept command '{command}'")]
    TerminalStatus {
        status: FeatureStatus,
        command: &'static str,
    },

    #[error("invalid transition from status '{from}' on command '{command}'")]
    InvalidTransition {
        from: FeatureStatus,
        command: &'static str,
    },

    #[error("workflow step name must not be empty")]
    EmptyStep,

    #[error("human task id must not be empty")]
    EmptyTaskId,

    #[error("reason must not be empty for command '{command}'")]
    EmptyReason { command: &'static str },

    #[error("cannot resolve human task when no human tasks are pending")]
    NoPendingHumanTasks,

    #[error("cannot complete feature while {pending} human task(s) are still pending")]
    PendingHumanTasks { pending: u32 },

    #[error("pending human task counter overflow")]
    PendingHumanTasksOverflow,

    #[error("unknown feature status: {0}")]
    UnknownStatus(String),
}

/// Pure transition function validating a lifecycle change without mutating input or doing IO.
pub fn transition(
    state: &FeatureState,
    command: FeatureCommand,
) -> Result<TransitionOutcome, TransitionError> {
    let command_name = command.name();

    if let FeatureCommand::Reopen { step, reason } = &command
        && state.status == FeatureStatus::Completed
    {
        if reason.trim().is_empty() {
            return Err(TransitionError::EmptyReason {
                command: command_name,
            });
        }
        if step.trim().is_empty() {
            return Err(TransitionError::EmptyStep);
        }
        return Ok(TransitionOutcome {
            next_state: FeatureState {
                status: FeatureStatus::Running,
                current_step: Some(step.clone()),
                pending_human_tasks: state.pending_human_tasks,
            },
            events: vec![
                FeatureDomainEvent::StatusChanged {
                    from: FeatureStatus::Completed,
                    to: FeatureStatus::Running,
                    reason: Some(reason.clone()),
                },
                FeatureDomainEvent::StepChanged {
                    from: state.current_step.clone(),
                    to: step.clone(),
                },
            ],
            interval_action: IntervalAction::Switch(IntervalKind::Active),
        });
    }

    if state.status.is_terminal() {
        return Err(TransitionError::TerminalStatus {
            status: state.status,
            command: command_name,
        });
    }

    match command {
        FeatureCommand::AdvanceStep { step } => {
            if step.trim().is_empty() {
                return Err(TransitionError::EmptyStep);
            }
            if state.status != FeatureStatus::Running {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Running,
                current_step: Some(step.clone()),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StepChanged {
                    from: state.current_step.clone(),
                    to: step,
                }],
                interval_action: IntervalAction::Keep,
            })
        }

        FeatureCommand::OpenHumanTask { task_id } => {
            if task_id.trim().is_empty() {
                return Err(TransitionError::EmptyTaskId);
            }
            if !matches!(
                state.status,
                FeatureStatus::Running | FeatureStatus::WaitingForUser
            ) {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let pending_count = state
                .pending_human_tasks
                .checked_add(1)
                .ok_or(TransitionError::PendingHumanTasksOverflow)?;
            let next_state = FeatureState {
                status: FeatureStatus::WaitingForUser,
                current_step: state.current_step.clone(),
                pending_human_tasks: pending_count,
            };
            let mut events = vec![FeatureDomainEvent::HumanTaskOpened {
                task_id,
                pending_count,
            }];
            let interval_action = if state.status == FeatureStatus::Running {
                events.push(FeatureDomainEvent::StatusChanged {
                    from: FeatureStatus::Running,
                    to: FeatureStatus::WaitingForUser,
                    reason: None,
                });
                IntervalAction::Switch(IntervalKind::HumanWait)
            } else {
                IntervalAction::Keep
            };
            Ok(TransitionOutcome {
                next_state,
                events,
                interval_action,
            })
        }

        FeatureCommand::ResolveHumanTask { task_id } => {
            if task_id.trim().is_empty() {
                return Err(TransitionError::EmptyTaskId);
            }
            if state.status != FeatureStatus::WaitingForUser {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            if state.pending_human_tasks == 0 {
                return Err(TransitionError::NoPendingHumanTasks);
            }
            let remaining_pending = state.pending_human_tasks - 1;
            let (next_status, interval_action) = if remaining_pending == 0 {
                (
                    FeatureStatus::Running,
                    IntervalAction::Switch(IntervalKind::Active),
                )
            } else {
                (FeatureStatus::WaitingForUser, IntervalAction::Keep)
            };
            let next_state = FeatureState {
                status: next_status,
                current_step: state.current_step.clone(),
                pending_human_tasks: remaining_pending,
            };
            let mut events = vec![FeatureDomainEvent::HumanTaskResolved {
                task_id,
                remaining_pending,
            }];
            if next_status != state.status {
                events.push(FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: next_status,
                    reason: None,
                });
            }
            Ok(TransitionOutcome {
                next_state,
                events,
                interval_action,
            })
        }

        FeatureCommand::Pause => {
            if !matches!(
                state.status,
                FeatureStatus::Running | FeatureStatus::WaitingForUser
            ) {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Paused,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Paused,
                    reason: None,
                }],
                interval_action: IntervalAction::Switch(IntervalKind::ManualPause),
            })
        }

        FeatureCommand::Resume => {
            if !matches!(
                state.status,
                FeatureStatus::Paused | FeatureStatus::Interrupted
            ) {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let (next_status, next_interval) = if state.pending_human_tasks > 0 {
                (FeatureStatus::WaitingForUser, IntervalKind::HumanWait)
            } else {
                (FeatureStatus::Running, IntervalKind::Active)
            };
            let next_state = FeatureState {
                status: next_status,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: next_status,
                    reason: None,
                }],
                interval_action: IntervalAction::Switch(next_interval),
            })
        }

        FeatureCommand::Block { reason } => {
            if reason.trim().is_empty() {
                return Err(TransitionError::EmptyReason {
                    command: command_name,
                });
            }
            // A wait with no pending task behind it can only be left by
            // blocking it: no answer will ever come to resolve it.
            let stale_wait =
                state.status == FeatureStatus::WaitingForUser && state.pending_human_tasks == 0;
            if state.status != FeatureStatus::Running && !stale_wait {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Blocked,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Blocked,
                    reason: Some(reason),
                }],
                interval_action: IntervalAction::Switch(IntervalKind::TechBlocked),
            })
        }

        FeatureCommand::Unblock => {
            if state.status != FeatureStatus::Blocked {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let (next_status, next_interval) = if state.pending_human_tasks > 0 {
                (FeatureStatus::WaitingForUser, IntervalKind::HumanWait)
            } else {
                (FeatureStatus::Running, IntervalKind::Active)
            };
            let next_state = FeatureState {
                status: next_status,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: next_status,
                    reason: None,
                }],
                interval_action: IntervalAction::Switch(next_interval),
            })
        }

        FeatureCommand::Interrupt { reason } => {
            if reason.trim().is_empty() {
                return Err(TransitionError::EmptyReason {
                    command: command_name,
                });
            }
            if state.status != FeatureStatus::Running {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Interrupted,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Interrupted,
                    reason: Some(reason),
                }],
                interval_action: IntervalAction::Switch(IntervalKind::Interrupted),
            })
        }

        FeatureCommand::Complete => {
            if state.status != FeatureStatus::Running {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            if state.pending_human_tasks > 0 {
                return Err(TransitionError::PendingHumanTasks {
                    pending: state.pending_human_tasks,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Completed,
                current_step: state.current_step.clone(),
                pending_human_tasks: 0,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Completed,
                    reason: None,
                }],
                interval_action: IntervalAction::Close,
            })
        }

        FeatureCommand::Fail { reason } => {
            if reason.trim().is_empty() {
                return Err(TransitionError::EmptyReason {
                    command: command_name,
                });
            }
            if !matches!(
                state.status,
                FeatureStatus::Running | FeatureStatus::Blocked | FeatureStatus::Interrupted
            ) {
                return Err(TransitionError::InvalidTransition {
                    from: state.status,
                    command: command_name,
                });
            }
            let next_state = FeatureState {
                status: FeatureStatus::Failed,
                current_step: state.current_step.clone(),
                pending_human_tasks: state.pending_human_tasks,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Failed,
                    reason: Some(reason),
                }],
                interval_action: IntervalAction::Close,
            })
        }

        FeatureCommand::Cancel { reason } => {
            let next_state = FeatureState {
                status: FeatureStatus::Cancelled,
                current_step: state.current_step.clone(),
                pending_human_tasks: 0,
            };
            Ok(TransitionOutcome {
                next_state,
                events: vec![FeatureDomainEvent::StatusChanged {
                    from: state.status,
                    to: FeatureStatus::Cancelled,
                    reason,
                }],
                interval_action: IntervalAction::Close,
            })
        }
        FeatureCommand::Reopen { .. } => Err(TransitionError::InvalidTransition {
            from: state.status,
            command: command_name,
        }),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn state(status: FeatureStatus, pending_human_tasks: u32) -> FeatureState {
        FeatureState {
            status,
            current_step: Some("implement".to_owned()),
            pending_human_tasks,
        }
    }

    fn all_commands() -> Vec<FeatureCommand> {
        vec![
            FeatureCommand::AdvanceStep {
                step: "verify".to_owned(),
            },
            FeatureCommand::OpenHumanTask {
                task_id: "t1".to_owned(),
            },
            FeatureCommand::ResolveHumanTask {
                task_id: "t1".to_owned(),
            },
            FeatureCommand::Pause,
            FeatureCommand::Resume,
            FeatureCommand::Block {
                reason: "build failed".to_owned(),
            },
            FeatureCommand::Unblock,
            FeatureCommand::Interrupt {
                reason: "daemon restarted".to_owned(),
            },
            FeatureCommand::Complete,
            FeatureCommand::Fail {
                reason: "unrecoverable".to_owned(),
            },
            FeatureCommand::Cancel {
                reason: Some("user cancelled".to_owned()),
            },
            FeatureCommand::Reopen {
                step: "developer".to_owned(),
                reason: "needs another pass".to_owned(),
            },
        ]
    }

    #[test]
    fn state_machine_status_metadata_and_parsing() {
        for status in FeatureStatus::ALL {
            assert_eq!(FeatureStatus::from_str(status.as_str()).unwrap(), status);
            assert_eq!(status.to_string(), status.as_str());
            assert_eq!(status.is_terminal(), status.interval_kind().is_none());
        }
        assert!(FeatureStatus::from_str("bogus").is_err());
        assert_eq!(
            FeatureStatus::Running.interval_kind(),
            Some(IntervalKind::Active)
        );
        assert_eq!(
            FeatureStatus::WaitingForUser.interval_kind(),
            Some(IntervalKind::HumanWait)
        );
        assert_eq!(
            FeatureStatus::Paused.interval_kind(),
            Some(IntervalKind::ManualPause)
        );
        assert_eq!(
            FeatureStatus::Blocked.interval_kind(),
            Some(IntervalKind::TechBlocked)
        );
        assert_eq!(
            FeatureStatus::Interrupted.interval_kind(),
            Some(IntervalKind::Interrupted)
        );
    }

    #[test]
    fn state_machine_terminal_statuses_reject_every_command() {
        for terminal in [
            FeatureStatus::Completed,
            FeatureStatus::Failed,
            FeatureStatus::Cancelled,
        ] {
            let current = state(terminal, 0);
            for cmd in all_commands() {
                if terminal == FeatureStatus::Completed
                    && matches!(cmd, FeatureCommand::Reopen { .. })
                {
                    let outcome = transition(&current, cmd).unwrap();
                    assert_eq!(outcome.next_state.status, FeatureStatus::Running);
                    assert_eq!(
                        outcome.next_state.current_step.as_deref(),
                        Some("developer")
                    );
                    continue;
                }
                let err = transition(&current, cmd.clone()).unwrap_err();
                assert_eq!(
                    err,
                    TransitionError::TerminalStatus {
                        status: terminal,
                        command: cmd.name(),
                    },
                    "terminal {terminal} accepted {cmd:?}"
                );
            }
        }
    }

    #[test]
    fn state_machine_exhaustive_valid_and_invalid_matrix() {
        for status in [
            FeatureStatus::Running,
            FeatureStatus::WaitingForUser,
            FeatureStatus::Paused,
            FeatureStatus::Blocked,
            FeatureStatus::Interrupted,
        ] {
            let pending = if status == FeatureStatus::WaitingForUser {
                1
            } else {
                0
            };
            let current = state(status, pending);
            for cmd in all_commands() {
                let expected_ok = matches!(
                    (status, &cmd),
                    (FeatureStatus::Running, FeatureCommand::AdvanceStep { .. })
                        | (FeatureStatus::Running, FeatureCommand::OpenHumanTask { .. })
                        | (FeatureStatus::Running, FeatureCommand::Pause)
                        | (FeatureStatus::Running, FeatureCommand::Block { .. })
                        | (FeatureStatus::Running, FeatureCommand::Interrupt { .. })
                        | (FeatureStatus::Running, FeatureCommand::Complete)
                        | (FeatureStatus::Running, FeatureCommand::Fail { .. })
                        | (FeatureStatus::Running, FeatureCommand::Cancel { .. })
                        | (
                            FeatureStatus::WaitingForUser,
                            FeatureCommand::OpenHumanTask { .. }
                        )
                        | (
                            FeatureStatus::WaitingForUser,
                            FeatureCommand::ResolveHumanTask { .. }
                        )
                        | (FeatureStatus::WaitingForUser, FeatureCommand::Pause)
                        | (FeatureStatus::WaitingForUser, FeatureCommand::Cancel { .. })
                        | (FeatureStatus::Paused, FeatureCommand::Resume)
                        | (FeatureStatus::Paused, FeatureCommand::Cancel { .. })
                        | (FeatureStatus::Blocked, FeatureCommand::Unblock)
                        | (FeatureStatus::Blocked, FeatureCommand::Fail { .. })
                        | (FeatureStatus::Blocked, FeatureCommand::Cancel { .. })
                        | (FeatureStatus::Interrupted, FeatureCommand::Resume)
                        | (FeatureStatus::Interrupted, FeatureCommand::Fail { .. })
                        | (FeatureStatus::Interrupted, FeatureCommand::Cancel { .. })
                );

                let res = transition(&current, cmd.clone());
                assert_eq!(
                    res.is_ok(),
                    expected_ok,
                    "status={status} cmd={cmd:?} got={res:?}"
                );
            }
        }
    }

    #[test]
    fn a_wait_with_no_pending_task_can_be_blocked_and_one_with_a_task_cannot() {
        let block = || FeatureCommand::Block {
            reason: "stale".to_owned(),
        };
        let stale = transition(&state(FeatureStatus::WaitingForUser, 0), block()).unwrap();
        assert_eq!(stale.next_state.status, FeatureStatus::Blocked);
        assert_eq!(
            stale.interval_action,
            IntervalAction::Switch(IntervalKind::TechBlocked)
        );
        assert!(transition(&state(FeatureStatus::WaitingForUser, 1), block()).is_err());
    }

    #[test]
    fn state_machine_advance_step_preserves_running_and_interval() {
        let initial = FeatureState::running("setter");
        let outcome = transition(
            &initial,
            FeatureCommand::AdvanceStep {
                step: "plan".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(outcome.next_state.status, FeatureStatus::Running);
        assert_eq!(outcome.next_state.current_step.as_deref(), Some("plan"));
        assert_eq!(outcome.interval_action, IntervalAction::Keep);
        assert_eq!(
            outcome.events,
            vec![FeatureDomainEvent::StepChanged {
                from: Some("setter".to_owned()),
                to: "plan".to_owned(),
            }]
        );

        // Blank step is rejected.
        assert_eq!(
            transition(
                &initial,
                FeatureCommand::AdvanceStep {
                    step: "   ".to_owned()
                }
            ),
            Err(TransitionError::EmptyStep)
        );
    }

    #[test]
    fn state_machine_human_tasks_open_multiple_and_resume_on_last_resolve() {
        let s0 = FeatureState::running("review");

        // Open first task -> waiting_for_user + human_wait.
        let o1 = transition(
            &s0,
            FeatureCommand::OpenHumanTask {
                task_id: "t1".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(o1.next_state.status, FeatureStatus::WaitingForUser);
        assert_eq!(o1.next_state.pending_human_tasks, 1);
        assert_eq!(
            o1.interval_action,
            IntervalAction::Switch(IntervalKind::HumanWait)
        );
        assert_eq!(o1.events.len(), 2);

        // Open second task -> stays waiting_for_user + Keep interval.
        let o2 = transition(
            &o1.next_state,
            FeatureCommand::OpenHumanTask {
                task_id: "t2".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(o2.next_state.status, FeatureStatus::WaitingForUser);
        assert_eq!(o2.next_state.pending_human_tasks, 2);
        assert_eq!(o2.interval_action, IntervalAction::Keep);
        assert_eq!(
            o2.events,
            vec![FeatureDomainEvent::HumanTaskOpened {
                task_id: "t2".to_owned(),
                pending_count: 2,
            }]
        );

        // Resolve first task -> stays waiting_for_user (1 remaining) + Keep.
        let o3 = transition(
            &o2.next_state,
            FeatureCommand::ResolveHumanTask {
                task_id: "t1".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(o3.next_state.status, FeatureStatus::WaitingForUser);
        assert_eq!(o3.next_state.pending_human_tasks, 1);
        assert_eq!(o3.interval_action, IntervalAction::Keep);

        // Resolve last task -> back to running + active.
        let o4 = transition(
            &o3.next_state,
            FeatureCommand::ResolveHumanTask {
                task_id: "t2".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(o4.next_state.status, FeatureStatus::Running);
        assert_eq!(o4.next_state.pending_human_tasks, 0);
        assert_eq!(
            o4.interval_action,
            IntervalAction::Switch(IntervalKind::Active)
        );
        assert_eq!(o4.events.len(), 2);
    }

    #[test]
    fn state_machine_pause_and_resume_respect_pending_human_tasks() {
        let waiting = state(FeatureStatus::WaitingForUser, 2);
        let paused = transition(&waiting, FeatureCommand::Pause).unwrap();
        assert_eq!(paused.next_state.status, FeatureStatus::Paused);
        assert_eq!(paused.next_state.pending_human_tasks, 2);
        assert_eq!(
            paused.interval_action,
            IntervalAction::Switch(IntervalKind::ManualPause)
        );

        let resumed_waiting = transition(&paused.next_state, FeatureCommand::Resume).unwrap();
        assert_eq!(
            resumed_waiting.next_state.status,
            FeatureStatus::WaitingForUser
        );
        assert_eq!(
            resumed_waiting.interval_action,
            IntervalAction::Switch(IntervalKind::HumanWait)
        );

        let running = state(FeatureStatus::Running, 0);
        let paused_running = transition(&running, FeatureCommand::Pause).unwrap();
        let resumed_running =
            transition(&paused_running.next_state, FeatureCommand::Resume).unwrap();
        assert_eq!(resumed_running.next_state.status, FeatureStatus::Running);
        assert_eq!(
            resumed_running.interval_action,
            IntervalAction::Switch(IntervalKind::Active)
        );
    }

    #[test]
    fn state_machine_validation_errors_for_empty_fields_and_inconsistent_counts() {
        let running = FeatureState::running("dev");

        assert_eq!(
            transition(
                &running,
                FeatureCommand::OpenHumanTask {
                    task_id: " ".to_owned()
                }
            ),
            Err(TransitionError::EmptyTaskId)
        );
        assert_eq!(
            transition(
                &running,
                FeatureCommand::Block {
                    reason: "".to_owned()
                }
            ),
            Err(TransitionError::EmptyReason { command: "block" })
        );
        assert_eq!(
            transition(
                &running,
                FeatureCommand::Interrupt {
                    reason: "\t".to_owned()
                }
            ),
            Err(TransitionError::EmptyReason {
                command: "interrupt"
            })
        );
        assert_eq!(
            transition(
                &running,
                FeatureCommand::Fail {
                    reason: "".to_owned()
                }
            ),
            Err(TransitionError::EmptyReason { command: "fail" })
        );

        // WaitingForUser with 0 pending tasks cannot resolve.
        let broken_waiting = state(FeatureStatus::WaitingForUser, 0);
        assert_eq!(
            transition(
                &broken_waiting,
                FeatureCommand::ResolveHumanTask {
                    task_id: "t1".to_owned()
                }
            ),
            Err(TransitionError::NoPendingHumanTasks)
        );

        // Running with pending tasks cannot complete.
        let broken_running = state(FeatureStatus::Running, 1);
        assert_eq!(
            transition(&broken_running, FeatureCommand::Complete),
            Err(TransitionError::PendingHumanTasks { pending: 1 })
        );

        // Cancel clears pending_human_tasks and closes the open interval.
        let waiting = state(FeatureStatus::WaitingForUser, 3);
        let cancelled = transition(
            &waiting,
            FeatureCommand::Cancel {
                reason: Some("no longer needed".to_owned()),
            },
        )
        .unwrap();
        assert_eq!(cancelled.next_state.status, FeatureStatus::Cancelled);
        assert_eq!(cancelled.next_state.pending_human_tasks, 0);
        assert_eq!(cancelled.interval_action, IntervalAction::Close);
    }
}
