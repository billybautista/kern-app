//! What a failed turn leads to: a wait for a usage limit, a new attempt of the
//! task, or the failure of the step. Also the start of each turn, which waits
//! for the provider and decides the model.

use agents::ErrorClass;
use protocol::FeatureEventKind;
use serde_json::json;
use tokio::sync::mpsc;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::feature_runner::{RunnerCommand, emit_feature_event};
use crate::task_models::{self, AfterFailure};
use crate::usage_limits::{Halted, wait_out_limits};
use crate::workflow_model::AgentDef;

/// The task a turn belongs to.
pub(crate) struct TaskRef<'a> {
    pub repo_id: &'a str,
    pub task_id: &'a str,
    pub step_id: &'a str,
}

/// Why the same unit of work runs again, carried to its next attempt.
pub(crate) enum UnitRetry {
    /// The provider reached its usage limit: not a failure.
    Limit,
    /// The turn failed and the task tries again with the failure in hand.
    Failed { message: String },
}

pub(crate) enum FailureVerdict {
    Wait,
    Retry,
    Fail,
}

/// The provider and model a turn starts with.
pub(crate) struct UnitModel {
    pub provider: String,
    pub model: Option<String>,
}

/// Waits while the provider of the turn is at its usage limit, then decides the
/// model. The model of a task is decided when it starts, so a change the user
/// made while the task waited counts.
pub(crate) async fn start_unit(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    agent: &AgentDef,
    task: Option<&TaskRef<'_>>,
) -> Result<Result<UnitModel, Halted>, EngineError> {
    let provider = wait_out_limits(shared, feature_id, cmd_rx, || async {
        match task {
            Some(task) => Ok(crate::task_flow::current_model(
                shared,
                feature_id,
                task.repo_id,
                task.task_id,
                agent,
            )
            .await?
            .1
            .model
            .provider),
            None => Ok(agent.provider.clone()),
        }
    })
    .await?;
    let provider = match provider {
        Ok(provider) => provider,
        Err(halted) => return Ok(Err(halted)),
    };
    Ok(Ok(match task {
        Some(task) => {
            let model = crate::task_flow::current_model(
                shared,
                feature_id,
                task.repo_id,
                task.task_id,
                agent,
            )
            .await?
            .1
            .model;
            UnitModel {
                provider: model.provider,
                model: model.model,
            }
        }
        None => UnitModel {
            provider,
            model: agent.model.clone(),
        },
    }))
}

/// Decides what a failed turn leads to. The caller already checked that the
/// turn wrote nothing outside its area.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn judge_failure(
    shared: &EngineShared,
    feature_id: &str,
    task: Option<&TaskRef<'_>>,
    agent: &AgentDef,
    provider: &str,
    class: ErrorClass,
    reset_at: Option<&str>,
) -> Result<FailureVerdict, EngineError> {
    if class == ErrorClass::RateLimit {
        shared
            .usage_limits
            .record(provider, reset_at, shared.clock.now_ms());
        return Ok(FailureVerdict::Wait);
    }
    let Some(task) = task.filter(|_| task_models::is_retryable(class)) else {
        return Ok(FailureVerdict::Fail);
    };
    let attempts = shared
        .store
        .record_task_failure(feature_id, task.repo_id, task.task_id)
        .await?;
    let row = shared
        .store
        .get_feature_task(feature_id, task.repo_id, task.task_id)
        .await?;
    let verdict = match task_models::after_failure(
        agent,
        &crate::task_flow::model_state(&row),
        attempts,
    ) {
        AfterFailure::Fail => FailureVerdict::Fail,
        AfterFailure::Retry => FailureVerdict::Retry,
        AfterFailure::GoUp { from, to, size } => {
            shared
                .store
                .mark_task_escalated(feature_id, task.repo_id, task.task_id)
                .await?;
            emit_feature_event(
                shared,
                feature_id,
                FeatureEventKind::Escalation,
                json!({
                    "stage": "task_model",
                    "repoId": task.repo_id,
                    "stepId": task.step_id,
                    "taskId": task.task_id,
                    "from": from.label(),
                    "to": to.label(),
                    "size": size.as_str(),
                    "attempts": attempts,
                    "reason": format!(
                        "La task '{}' falló {attempts} veces con {}: el próximo intento usa {}, el modelo del tamaño {}.",
                        task.task_id,
                        from.label(),
                        to.label(),
                        size.as_str()
                    ),
                }),
            )
            .await?;
            FailureVerdict::Retry
        }
    };
    if matches!(verdict, FailureVerdict::Retry) {
        crate::work_queue::publish_queue_change(shared, feature_id).await;
    }
    Ok(verdict)
}

/// Added to the prompt of a task that runs again after a failed attempt.
pub(crate) fn failed_attempt_notice(message: &str) -> String {
    format!(
        "# Intento anterior fallido\nEl intento anterior de esta task terminó con este error:\n```\n{}\n```",
        message.trim()
    )
}
