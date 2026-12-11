//! What a failed turn leads to: a wait for a usage limit, a new attempt of the
//! task, or the failure of the step. Also the start of each turn, which waits
//! for the provider and decides the model.

use agents::model_tiers::{ModelTier, closest_tiers, tier_in, tier_of};
use agents::{AuthState, ErrorClass, ProviderModel};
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
/// model the user chose for the task is kept: it has no fallbacks, and says so
/// in the second value.
async fn agent_chain(
    shared: &EngineShared,
    feature_id: &str,
    agent: &AgentDef,
    task: Option<&TaskRef<'_>>,
) -> Result<(Vec<Candidate>, bool), EngineError> {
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
    Ok((chain, chosen))
}

/// The models the next turn may still try: the agent's chain without the
/// providers that could not log in or start for this feature, then other
/// installed providers with a model of a similar level. So a model without
/// fallbacks that reaches its limit, or a broken CLI, does not stop the task
/// while another one can do it. The chain always goes first; a model the user
/// chose for the task only gives way when its CLI cannot start.
async fn untried_chain(
    shared: &EngineShared,
    feature_id: &str,
    agent: &AgentDef,
    task: Option<&TaskRef<'_>>,
) -> Result<Vec<Candidate>, EngineError> {
    let (chain, chosen) = agent_chain(shared, feature_id, agent, task).await?;
    let failed = shared.usage_limits.start_failures(feature_id);
    let mut left = untried(&chain, &failed);
    let exhausted = left.is_empty();
    if chosen && !exhausted {
        return Ok(left);
    }
    let snapshot = shared.providers.list().await;
    if exhausted {
        // What the providers say now is what a later change is measured
        // against, to try again by itself a task this leaves blocked.
        let _first_look = shared
            .start_heal
            .providers_changed(crate::start_heal::fingerprint(&snapshot.providers));
    }
    let installed: Vec<Installed> = snapshot
        .providers
        .into_iter()
        .filter(|entry| entry.status.installed)
        .map(|entry| Installed {
            id: entry.id,
            auth: entry.status.authenticated,
            models: entry.models,
        })
        .collect();
    left.extend(stand_ins(&chain, &failed, &installed));
    Ok(left)
}

/// An installed provider, as the stand-ins see it.
struct Installed {
    id: String,
    auth: AuthState,
    models: Vec<ProviderModel>,
}

/// The candidates of `chain` whose provider did not fail to start.
fn untried(chain: &[Candidate], failed: &[String]) -> Vec<Candidate> {
    chain
        .iter()
        .filter(|candidate| !failed.contains(&candidate.provider))
        .cloned()
        .collect()
}

/// Installed providers outside `chain` that did not fail, the logged-in ones
/// first, each with its model closest in level to the chain's primary: the
/// same level, then a cheaper one, then a stronger one.
fn stand_ins(chain: &[Candidate], failed: &[String], installed: &[Installed]) -> Vec<Candidate> {
    let Some(primary) = chain.first() else {
        return Vec::new();
    };
    let tier = installed
        .iter()
        .find(|entry| entry.id == primary.provider)
        .map_or_else(
            || {
                primary
                    .model
                    .as_deref()
                    .map_or(ModelTier::Standard, |id| tier_of(id, ""))
            },
            |entry| tier_in(&entry.models, primary.model.as_deref()),
        );
    let order = closest_tiers(tier);
    let mut picks: Vec<(u8, usize, Candidate)> = installed
        .iter()
        .filter(|entry| {
            !failed.contains(&entry.id) && !chain.iter().any(|c| c.provider == entry.id)
        })
        .filter_map(|entry| {
            let auth = match entry.auth {
                AuthState::Authenticated => 0,
                AuthState::Unknown => 1,
                AuthState::Unauthenticated => return None,
            };
            let best = entry
                .models
                .iter()
                .filter_map(|model| {
                    let rank = order
                        .iter()
                        .position(|t| *t == tier_of(&model.id, &model.name))?;
                    Some((rank, !model.is_default, model))
                })
                .min_by_key(|(rank, not_default, _)| (*rank, *not_default));
            let (rank, model) = match best {
                Some((rank, _, model)) => (rank, Some(model.id.clone())),
                None => (order.len(), None),
            };
            Some((
                auth,
                rank,
                Candidate {
                    provider: entry.id.clone(),
                    model,
                },
            ))
        })
        .collect();
    picks.sort_by_key(|(auth, rank, _)| (*auth, *rank));
    picks
        .into_iter()
        .map(|(_, _, candidate)| candidate)
        .collect()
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
    let chosen = wait_out_limits(shared, feature_id, cmd_rx, || async {
        let left = untried_chain(shared, feature_id, agent, task).await?;
        if left.is_empty() {
            // Nothing left to try (the feature stopped while it waited, and
            // came back): the whole chain gets another chance.
            shared.usage_limits.clear_start_failures(feature_id);
            return Ok(agent_chain(shared, feature_id, agent, task).await?.0);
        }
        Ok(left)
    })
    .await?;
    let chosen = match chosen {
        Ok((_, chosen)) => chosen,
        Err(halted) => return Ok(Err(halted)),
    };
    let (chain, _) = agent_chain(shared, feature_id, agent, task).await?;
    if chain.first() == Some(&chosen) {
        shared.usage_limits.clear_fallback(feature_id);
    } else {
        let outside = !chain.contains(&chosen);
        note_fallback(shared, feature_id, agent, chain.first(), &chosen, outside).await?;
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
    outside: bool,
) -> Result<(), EngineError> {
    let now = shared.clock.now_ms();
    let from = primary.map(label).unwrap_or_default();
    let blocked =
        primary.and_then(|primary| shared.usage_limits.blocked_until(&primary.provider, now));
    // The primary can still run but warned its quota is about to run out.
    let warned = match blocked {
        Some(_) => None,
        None => {
            primary.and_then(|primary| shared.usage_limits.warned_until(&primary.provider, now))
        }
    };
    let until = blocked
        .or(warned)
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
    let start_failed = primary.is_some_and(|primary| {
        shared
            .usage_limits
            .start_failures(feature_id)
            .contains(&primary.provider)
    });
    let reason = match &until {
        Some(until) if warned.is_some() && outside => format!(
            "{} sigue con {}, un modelo de nivel parecido: {from} avisó que su cuota está por agotarse; vuelve a {from} después de {until}.",
            agent.name,
            label(chosen)
        ),
        Some(until) if warned.is_some() => format!(
            "{} sigue con {}: {from} avisó que su cuota está por agotarse; vuelve a {from} después de {until}.",
            agent.name,
            label(chosen)
        ),
        _ if outside && start_failed => format!(
            "{} sigue con {}, que no está en su cadena: {from} no pudo arrancar y no le quedaba otro modelo.",
            agent.name,
            label(chosen)
        ),
        Some(until) if outside => format!(
            "{} sigue con {}, un modelo de nivel parecido: {from} no puede correr hasta {until} y no tenía respaldo libre.",
            agent.name,
            label(chosen)
        ),
        None if outside => format!(
            "{} sigue con {}, un modelo de nivel parecido: {from} no puede correr ahora y no tenía respaldo libre.",
            agent.name,
            label(chosen)
        ),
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
    // A provider that cannot log in or run is skipped, and the turn goes on
    // with a model it has not tried yet: its chain, then another installed
    // provider. With nothing left the step stops, and the next attempt starts
    // from the whole chain again.
    if matches!(class, ErrorClass::Auth | ErrorClass::Environment) {
        shared
            .usage_limits
            .mark_unavailable(provider, shared.clock.now_ms());
        shared.usage_limits.note_start_failure(feature_id, provider);
        if !untried_chain(shared, feature_id, agent, task)
            .await?
            .is_empty()
        {
            return Ok(FailureVerdict::Wait);
        }
        shared.usage_limits.clear_start_failures(feature_id);
        return Ok(FailureVerdict::Fail);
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
/// on. Kern already tried its other models and the other installed providers.
pub(crate) fn start_failure_reason(agent: &str, provider: &str, error: &str) -> String {
    let (class, _) = agents::classify_provider_error(error, None, None);
    let fix = match class {
        ErrorClass::Auth => {
            format!("Iniciá sesión en {provider} desde la terminal y tocá Reanudar.")
        }
        _ if error.contains("No such file") || error.contains("not found") => format!(
            "Instalá {provider}, o revisá que esté en el PATH de tu terminal, y tocá Reanudar."
        ),
        _ => "Revisá que funcione desde la terminal y tocá Reanudar.".to_owned(),
    };
    format!(
        "{agent} no pudo arrancar con {provider}: {}\n\nKern probó con sus otros modelos y con los demás providers instalados, y ninguno arrancó. {fix} También podés cambiar el modelo de sus subtasks con «Cambiar modelo» o agregarle un respaldo en Equipo.",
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

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(provider: &str) -> Candidate {
        Candidate {
            provider: provider.to_owned(),
            model: None,
        }
    }

    fn ids(candidates: &[Candidate]) -> Vec<&str> {
        candidates.iter().map(|c| c.provider.as_str()).collect()
    }

    #[test]
    fn the_chain_never_goes_back_to_a_provider_that_failed_to_start() {
        let chain = [candidate("a"), candidate("b"), candidate("c")];
        let failed = vec!["a".to_owned()];
        assert_eq!(ids(&untried(&chain, &failed)), ["b", "c"]);
        // The last one failing leaves nothing: the chain does not cycle back.
        let failed = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert!(untried(&chain, &failed).is_empty());
    }

    #[test]
    fn a_chosen_model_alone_is_exhausted_by_its_own_failure() {
        let chain = [candidate("claude")];
        assert!(untried(&chain, &["claude".to_owned()]).is_empty());
    }

    fn installed(id: &str, auth: AuthState, models: &[(&str, bool)]) -> Installed {
        Installed {
            id: id.to_owned(),
            auth,
            models: models
                .iter()
                .map(|(model, is_default)| ProviderModel {
                    id: (*model).to_owned(),
                    name: (*model).to_owned(),
                    is_default: *is_default,
                    efforts: Vec::new(),
                })
                .collect(),
        }
    }

    fn picked(candidates: &[Candidate]) -> Vec<(&str, Option<&str>)> {
        candidates
            .iter()
            .map(|c| (c.provider.as_str(), c.model.as_deref()))
            .collect()
    }

    #[test]
    fn a_stand_in_runs_a_model_of_the_same_level_or_the_next_one() {
        let installed = vec![
            installed(
                "claude",
                AuthState::Authenticated,
                &[("opus", true), ("haiku", false)],
            ),
            installed(
                "codex",
                AuthState::Authenticated,
                &[("gpt-6", true), ("gpt-6-pro", false)],
            ),
            installed("cursor", AuthState::Authenticated, &[("grok-mini", true)]),
        ];
        // Opus is strong: the stand-ins bring their strong model, or the
        // closest one they have.
        assert_eq!(
            picked(&stand_ins(&[candidate("claude")], &[], &installed)),
            [("codex", Some("gpt-6-pro")), ("cursor", Some("grok-mini"))]
        );
        // Haiku is fast: the provider with a fast model goes first, then the
        // one whose closest model is standard.
        let fast = [Candidate {
            provider: "claude".to_owned(),
            model: Some("haiku".to_owned()),
        }];
        assert_eq!(
            picked(&stand_ins(&fast, &[], &installed)),
            [("cursor", Some("grok-mini")), ("codex", Some("gpt-6"))]
        );
        assert_eq!(
            picked(&stand_ins(&fast, &[], &installed[..1])),
            Vec::<(&str, Option<&str>)>::new()
        );
    }

    #[test]
    fn stand_ins_are_installed_providers_outside_the_chain_logged_in_first() {
        let chain = [candidate("claude")];
        let installed = vec![
            installed("claude", AuthState::Authenticated, &[]),
            installed("cursor", AuthState::Unknown, &[]),
            installed("antigravity", AuthState::Unauthenticated, &[]),
            installed("codex", AuthState::Authenticated, &[]),
        ];
        let failed = vec!["claude".to_owned()];
        assert_eq!(
            ids(&stand_ins(&chain, &failed, &installed)),
            ["codex", "cursor"]
        );
        // A stand-in that failed too is not tried again.
        let failed = vec!["claude".to_owned(), "codex".to_owned()];
        assert_eq!(ids(&stand_ins(&chain, &failed, &installed)), ["cursor"]);
        assert!(stand_ins(&chain, &failed, &[]).is_empty());
    }

    #[test]
    fn the_block_reason_says_what_to_do() {
        let logged_out = start_failure_reason("Dev", "claude", "Error: not logged in");
        assert!(logged_out.contains("Iniciá sesión en claude"));
        let missing = start_failure_reason(
            "Dev",
            "claude",
            "failed to spawn process 'claude': No such file or directory (os error 2)",
        );
        assert!(missing.contains("Instalá claude"));
        assert!(missing.contains("probó"));
    }
}
