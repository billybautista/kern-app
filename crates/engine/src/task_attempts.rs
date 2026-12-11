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
use crate::usage_limits::{Candidate, Halted, wait_out_limits};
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

/// The models a turn may run on: the primary, then the agent's fallbacks. A
/// model the user chose for the task is kept: it has no fallbacks.
async fn chain_of(
    shared: &EngineShared,
    feature_id: &str,
    agent: &AgentDef,
    task: Option<&TaskRef<'_>>,
) -> Result<Vec<Candidate>, EngineError> {
    let (primary, chosen) = match task {
        Some(task) => {
            let effective = crate::task_flow::current_model(
                shared,
                feature_id,
                task.repo_id,
                task.task_id,
                agent,
            )
            .await?
            .1;
            (
                Candidate {
                    provider: effective.model.provider,
                    model: effective.model.model,
                },
                effective.chosen,
            )
        }
        None => (
            Candidate {
                provider: agent.provider.clone(),
                model: agent.model.clone(),
            },
            false,
        ),
    };
    let mut chain = vec![primary];
    if !chosen {
        for fallback in &agent.fallbacks {
            let candidate = Candidate {
                provider: fallback.provider.clone(),
                model: fallback.model.clone(),
            };
            if !chain.contains(&candidate) {
                chain.push(candidate);
            }
        }
    }
    Ok(chain)
}

/// Waits until a model of the turn's chain can run, then decides the model.
/// The model of a task is decided when it starts, so a change the user made
/// while the task waited counts. Running on a fallback is told once.
pub(crate) async fn start_unit(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    agent: &AgentDef,
    task: Option<&TaskRef<'_>>,
) -> Result<Result<UnitModel, Halted>, EngineError> {
    let chosen = wait_out_limits(shared, feature_id, cmd_rx, || {
        chain_of(shared, feature_id, agent, task)
    })
    .await?;
    let (index, chosen) = match chosen {
        Ok(chosen) => chosen,
        Err(halted) => return Ok(Err(halted)),
    };
    if index == 0 {
        shared.usage_limits.clear_fallback(feature_id);
    } else {
        let primary = chain_of(shared, feature_id, agent, task)
            .await?
            .into_iter()
            .next();
        note_fallback(shared, feature_id, agent, primary.as_ref(), &chosen).await?;
    }
    Ok(Ok(UnitModel {
        provider: chosen.provider,
        model: chosen.model,
    }))
}

fn label(candidate: &Candidate) -> String {
    match &candidate.model {
        Some(model) => format!("{} ({model})", candidate.provider),
        None => candidate.provider.clone(),
    }
}

/// Tells the feature that an agent goes on with a fallback, and why. Told
/// once per switch.
async fn note_fallback(
    shared: &EngineShared,
    feature_id: &str,
    agent: &AgentDef,
    primary: Option<&Candidate>,
    chosen: &Candidate,
) -> Result<(), EngineError> {
    let now = shared.clock.now_ms();
    let from = primary.map(label).unwrap_or_default();
    let until = primary
        .and_then(|primary| shared.usage_limits.blocked_until(&primary.provider, now))
        .and_then(|ms| kern_core::format_rfc3339_ms(ms).ok());
    let info = protocol::ModelFallbackInfo {
        agent: agent.name.clone(),
        from: from.clone(),
        provider: chosen.provider.clone(),
        to: label(chosen),
        until: until.clone(),
    };
    if !shared.usage_limits.note_fallback(feature_id, info) {
        return Ok(());
    }
    let reason = match &until {
        Some(until) => format!(
            "{} sigue con {}: {from} no puede correr hasta {until}.",
            agent.name,
            label(chosen)
        ),
        None => format!(
            "{} sigue con {}: {from} no puede correr ahora.",
            agent.name,
            label(chosen)
        ),
    };
    emit_feature_event(
        shared,
        feature_id,
        FeatureEventKind::Escalation,
        json!({
            "stage": "model_fallback",
            "agentId": agent.id,
            "from": from,
            "to": label(chosen),
            "until": until,
            "reason": reason,
        }),
    )
    .await?;
    crate::work_queue::publish_queue_change(shared, feature_id).await;
    Ok(())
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
    // A provider that cannot log in or run is skipped when the agent has
    // another one to go on with; without one the step fails as before.
    if matches!(class, ErrorClass::Auth | ErrorClass::Environment)
        && agent
            .fallbacks
            .iter()
            .any(|fallback| fallback.provider != provider)
    {
        shared
            .usage_limits
            .mark_unavailable(provider, shared.clock.now_ms());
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

/// Why a step stopped because its agent's CLI could not start, and how to go
/// on: another model for the agent, or a fallback in its chain.
pub(crate) fn start_failure_reason(agent: &str, provider: &str, error: &str) -> String {
    format!(
        "{agent} no pudo arrancar con {provider}: {}\n\nCambiá el modelo de sus subtasks con «Cambiar modelo», o agregale un modelo de respaldo en Equipo, y tocá Reanudar.",
        error.trim()
    )
}

/// Added to the prompt of a task that runs again after a failed attempt.
pub(crate) fn failed_attempt_notice(message: &str) -> String {
    format!(
        "# Intento anterior fallido\nEl intento anterior de esta task terminó con este error:\n```\n{}\n```",
        message.trim()
    )
}
