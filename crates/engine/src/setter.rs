//! Built-in read-only Setter agent: analyzes workspace repos and produces
//! versioned, schema-validated briefs with optional clarification turns.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use agents::{AgentEvent, PermissionMode, SessionHandle, SessionRequest, TurnInput};
use git::GitCli;
use kern_core::{
    EnvPolicy, FeatureStatus as CoreFeatureStatus, HumanTaskKind, HumanTaskOption, HumanTaskStatus,
};
use protocol::{
    Brief, BriefVersion, FeatureEventKind, FeatureEventParams, FeatureStatus, FeatureSummary,
    HumanTaskItem,
};
use serde_json::{Value, json};
use store::{Feature, NewHumanTask, Repository};
use tokio::sync::mpsc;

use crate::brief_schema::{setter_output_schema, validate_brief_output};
use crate::builtin_templates::PROMPT_SETTER_MD;
use crate::checkout_guard::{
    clear_persisted_baselines, ensure_persisted_baselines, format_outside_writes_reason,
    verify_against_baselines,
};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::{CrashPoint, FeatureNotification};
use crate::feature_runner::RunnerCommand;
use crate::role_assignments::resolve_feature_setter;

pub const SETTER_STEP: &str = "setter";
pub const BRIEF_STEP: &str = "brief";
pub const BRIEF_QUESTIONS_STEP: &str = "brief_questions";
pub const WORKFLOW_STEP: &str = "workflow";

/// Runs the initial Setter turn for a newly created feature (or a follow-up
/// adjustment turn when `user_feedback` is `Some`).
pub(crate) async fn run_setter_turn(
    shared: &EngineShared,
    feature_id: &str,
    user_feedback: Option<String>,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<(), EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let attachments = shared.store.list_feature_attachments(feature_id).await?;

    let latest_brief_version = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .map_or(0, |b| b.version);
    let setter_cycle = latest_brief_version + 1;

    // Persist or reload the pre-turn checkout baseline for every workspace repo (AC-2).
    // Reloading on pause/restart ensures writes made before a crash are never masked.
    let git_cli = GitCli::new(shared.git_config.clone());
    let baselines = ensure_persisted_baselines(
        shared,
        feature_id,
        SETTER_STEP,
        setter_cycle,
        &ws.repositories,
    )
    .await?;
    let pre_existing_changes = verify_against_baselines(&git_cli, &baselines).await;
    if !pre_existing_changes.is_empty() {
        let reason = format_outside_writes_reason(&pre_existing_changes);
        block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason).await?;
        return Ok(());
    }

    let (provider, setter_model) = resolve_feature_setter(shared, feature_id).await?;
    let provider_id = provider.id().to_owned();

    let working_dir = resolve_setter_working_dir(&ws.workspace.root_path, &ws.repositories, shared);
    let repo_names: Vec<String> = ws.repositories.iter().map(|r| r.name.clone()).collect();

    let session_req = SessionRequest {
        role: "setter".to_owned(),
        sandbox_profile: Some(shared.agent_filesystem_profile(
            &ws.repositories,
            &working_dir,
            &[],
        )?),
        working_dir,
        writable_roots: Vec::new(),
        readable_roots: ws
            .repositories
            .iter()
            .map(|repo| PathBuf::from(&repo.path))
            .collect(),
        permission_mode: PermissionMode::ReadOnly,
        env_policy: EnvPolicy::minimal(),
        env_overrides: Default::default(),
        instructions: PROMPT_SETTER_MD.to_owned(),
        output_schema: Some(setter_output_schema()),
        model: setter_model,
        effort: None,
        timeout: agents::DEFAULT_TURN_TIMEOUT,
        redactor: shared.redactor.clone(),
        skills: Vec::new(),
    };

    // Reuse or open the Setter session persisted under (feature_id, "setter", "workspace").
    let session = match shared
        .store
        .get_agent_session(feature_id, "setter", "workspace")
        .await?
    {
        Some(existing) if existing.provider == provider_id && provider.capabilities().resume => {
            match provider
                .resume_session(existing.session_id.clone(), session_req.clone())
                .await
            {
                Ok(h) => h,
                Err(_) => provider.open_session(session_req.clone()).await?,
            }
        }
        _ => provider.open_session(session_req.clone()).await?,
    };

    shared
        .store
        .upsert_agent_session(
            feature_id,
            SETTER_STEP,
            "setter",
            "workspace",
            &provider_id,
            &session.id,
            "open",
        )
        .await?;

    let pending = shared.store.pending_brief_adjustment(feature_id).await?;
    let current_brief_json = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .map(|brief| brief.brief_json);
    let feedback = pending
        .as_ref()
        .map(|message| message.text.clone())
        .or(user_feedback);
    // The accepted adjustment is already durable. A crash here leaves it pending
    // so the next session can rebuild the revision without a second message.
    if feedback.is_some() && shared.should_crash(&CrashPoint::BeforeSetterFollowupTurn) {
        return Ok(());
    }
    let prompt = match &feedback {
        None => {
            let conversation = shared
                .store
                .task_conversation(feature_id)
                .await?
                .map(|text| shared.redactor.redact(&text));
            build_initial_setter_prompt(
                &feature,
                &ws.repositories,
                &attachments,
                conversation.as_deref(),
            )
        }
        Some(text) => build_followup_setter_prompt(&feature, current_brief_json.as_deref(), text),
    };

    // Attempt 1 + at most 1 schema-repair retry on invalid output.
    // Every turn exit path (valid, invalid, or paused) verifies the persisted checkout baseline.
    let mut session = session;
    let mut first = execute_and_validate_setter_turn(
        shared,
        feature_id,
        setter_cycle,
        &provider,
        session_req.model.as_deref(),
        &session,
        prompt.clone(),
        &repo_names,
        cmd_rx,
    )
    .await;
    if matches!(first, SetterTurnOutcome::TimedOut(_))
        && verify_against_baselines(&git_cli, &baselines)
            .await
            .is_empty()
    {
        session = provider.open_session(session_req.clone()).await?;
        first = execute_and_validate_setter_turn(
            shared,
            feature_id,
            setter_cycle,
            &provider,
            session_req.model.as_deref(),
            &session,
            prompt,
            &repo_names,
            cmd_rx,
        )
        .await;
    }
    let brief = match first {
        SetterTurnOutcome::Crashed | SetterTurnOutcome::Cancelled => return Ok(()),
        SetterTurnOutcome::Paused => {
            let outside = verify_against_baselines(&git_cli, &baselines).await;
            if !outside.is_empty() {
                let reason = format_outside_writes_reason(&outside);
                block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason).await?;
            }
            return Ok(());
        }
        SetterTurnOutcome::Valid(boxed) => {
            let b = *boxed;
            let outside = verify_against_baselines(&git_cli, &baselines).await;
            if !outside.is_empty() {
                let reason = format_outside_writes_reason(&outside);
                block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason).await?;
                return Ok(());
            }
            b
        }
        SetterTurnOutcome::TimedOut(errors) => {
            let outside = verify_against_baselines(&git_cli, &baselines).await;
            let reason = if outside.is_empty() {
                format!("El Setter no respondió: {}", errors.join("; "))
            } else {
                format_outside_writes_reason(&outside)
            };
            block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason).await?;
            return Ok(());
        }
        SetterTurnOutcome::Invalid(first_errors) => {
            let outside = verify_against_baselines(&git_cli, &baselines).await;
            if !outside.is_empty() {
                let reason = format_outside_writes_reason(&outside);
                block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason).await?;
                return Ok(());
            }
            let repair_prompt = format!(
                "Your previous response did not match the Brief JSON schema or semantic rules:\n- {}\n\nReturn ONLY a valid JSON object matching the schema with correlative AC-1..AC-n IDs, at most 2 questions, and valid workspace repository names ({}).",
                first_errors.join("\n- "),
                repo_names.join(", ")
            );
            match execute_and_validate_setter_turn(
                shared,
                feature_id,
                setter_cycle,
                &provider,
                session_req.model.as_deref(),
                &session,
                repair_prompt,
                &repo_names,
                cmd_rx,
            )
            .await
            {
                SetterTurnOutcome::Crashed | SetterTurnOutcome::Cancelled => return Ok(()),
                SetterTurnOutcome::Paused => {
                    let outside = verify_against_baselines(&git_cli, &baselines).await;
                    if !outside.is_empty() {
                        let reason = format_outside_writes_reason(&outside);
                        block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason)
                            .await?;
                    }
                    return Ok(());
                }
                SetterTurnOutcome::Valid(boxed) => {
                    let b = *boxed;
                    let outside = verify_against_baselines(&git_cli, &baselines).await;
                    if !outside.is_empty() {
                        let reason = format_outside_writes_reason(&outside);
                        block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason)
                            .await?;
                        return Ok(());
                    }
                    b
                }
                SetterTurnOutcome::Invalid(second_errors)
                | SetterTurnOutcome::TimedOut(second_errors) => {
                    let outside = verify_against_baselines(&git_cli, &baselines).await;
                    if !outside.is_empty() {
                        let reason = format_outside_writes_reason(&outside);
                        block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason)
                            .await?;
                        return Ok(());
                    }
                    let reason = format!(
                        "El Setter produjo un brief inválido tras un reintento: {}",
                        second_errors.join("; ")
                    );
                    block_feature_with_technical_task(shared, feature_id, SETTER_STEP, &reason)
                        .await?;
                    return Ok(());
                }
            }
        }
    };

    // Checkout verified clean: clear persisted baseline before publishing brief version.
    clear_persisted_baselines(shared, feature_id, SETTER_STEP, setter_cycle).await?;

    let brief_json = serde_json::to_string(&brief)?;
    let safe_brief_json = shared.redactor.redact(&brief_json);
    let adjustment_id = pending.as_ref().map(|message| message.id.clone());
    let published = shared
        .store
        .publish_brief_version(feature_id, &safe_brief_json, adjustment_id.as_deref())
        .await?;

    if published.created {
        let parsed_brief: Brief = serde_json::from_str(&published.brief.brief_json)?;
        let brief_version = BriefVersion {
            version: published.brief.version,
            brief: parsed_brief,
            created_at: published.brief.created_at.clone(),
            approved_at: published.brief.approved_at.clone(),
        };
        let ev_payload = serde_json::to_value(&brief_version)?;
        let ev_row = shared
            .store
            .append_feature_event(feature_id, "brief_version", &ev_payload.to_string(), None)
            .await?;
        shared
            .events
            .publish(FeatureNotification::FeatureEvent(FeatureEventParams {
                feature_id: feature_id.to_owned(),
                seq: Some(ev_row.seq),
                kind: FeatureEventKind::BriefVersion,
                turn_id: None,
                payload: ev_payload,
            }));
    }

    crate::task_size::record_promotion(shared, feature_id).await?;
    ensure_brief_review_task(shared, feature_id).await?;
    Ok(())
}

/// Opens the question or approval task for the current brief when one is not
/// already pending or resolved for that version.
pub(crate) async fn ensure_brief_review_task(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<(), EngineError> {
    if shared
        .store
        .pending_brief_adjustment(feature_id)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let Some(record) = shared.store.get_feature_brief(feature_id, None).await? else {
        return Ok(());
    };
    if record.approved_at.is_some() {
        return Ok(());
    }
    let parsed_brief: Brief = serde_json::from_str(&record.brief_json)?;
    // Once started, the brief is approved with the plan; only questions are apart.
    let started = shared
        .store
        .get_feature(feature_id)
        .await?
        .workflow_started_at
        .is_some();
    if started && parsed_brief.questions.is_empty() {
        return Ok(());
    }
    let (step, logical_key) = if parsed_brief.questions.is_empty() {
        (BRIEF_STEP, format!("approval:brief:{}", record.version))
    } else {
        (
            BRIEF_QUESTIONS_STEP,
            format!("question:brief:{}", record.version),
        )
    };
    if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
        && existing.status != HumanTaskStatus::Cancelled
    {
        return Ok(());
    }
    if shared
        .store
        .find_pending_task(feature_id, BRIEF_STEP)
        .await?
        .is_some()
        || shared
            .store
            .find_pending_task(feature_id, BRIEF_QUESTIONS_STEP)
            .await?
            .is_some()
    {
        return Ok(());
    }

    let task_input = if parsed_brief.questions.is_empty() && parsed_brief.suggested_size.is_some() {
        // A sized task is not approved here: starting it leads to its one approval.
        NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.to_owned(),
            kind: HumanTaskKind::Approval,
            title: format!("Brief listo (v{})", record.version),
            instructions_md: format!(
                "## Resumen\n\n{}\n\nTamaño propuesto: {}. {}",
                parsed_brief.summary,
                parsed_brief
                    .suggested_size
                    .map(crate::task_size::size_name)
                    .unwrap_or_default(),
                parsed_brief.size_reason.as_deref().unwrap_or_default()
            ),
            options: vec![
                HumanTaskOption {
                    id: "start".to_owned(),
                    label: "Iniciar".to_owned(),
                    description: None,
                },
                HumanTaskOption {
                    id: "revise".to_owned(),
                    label: "Pedir ajustes".to_owned(),
                    description: None,
                },
            ],
            expected_response: "Iniciá la task o pedí un ajuste.".to_owned(),
        }
    } else if parsed_brief.questions.is_empty() {
        NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.to_owned(),
            kind: HumanTaskKind::Approval,
            title: format!("Aprobar brief (v{})", record.version),
            instructions_md: format!(
                "## Resumen\n\n{}\n\nRepos afectados: {}",
                parsed_brief.summary,
                parsed_brief
                    .affected_repos
                    .iter()
                    .map(|r| r.repo.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            options: vec![
                HumanTaskOption {
                    id: "approve".to_owned(),
                    label: "Aprobar brief".to_owned(),
                    description: Some("Continuar a selección de workflow".to_owned()),
                },
                HumanTaskOption {
                    id: "revise".to_owned(),
                    label: "Pedir ajustes".to_owned(),
                    description: Some(
                        "Enviar comentarios al Setter para una nueva versión".to_owned(),
                    ),
                },
            ],
            expected_response: "Aprobá el brief o enviá un ajuste con feature.brief_message."
                .to_owned(),
        }
    } else {
        let mut md = format!(
            "## Preguntas del Setter (Brief v{})\n\n{}\n\n",
            record.version, parsed_brief.summary
        );
        for q in &parsed_brief.questions {
            md.push_str(&format!("- **{}**: {}\n  _{}_\n", q.id, q.question, q.why));
            if let Some(opts) = &q.options
                && !opts.is_empty()
            {
                md.push_str(&format!("  Opciones: {}\n", opts.join(" | ")));
            }
        }
        NewHumanTask {
            feature_id: feature_id.to_owned(),
            step: step.to_owned(),
            kind: HumanTaskKind::Question,
            title: format!("Responder preguntas del brief (v{})", record.version),
            instructions_md: md,
            options: vec![],
            expected_response:
                "Respondé con las aclaraciones para generar una nueva versión del brief.".to_owned(),
        }
    };
    let Some(receipt) = shared
        .store
        .create_brief_review_task(
            task_input,
            &logical_key,
            record.version,
            Some(&shared.redactor),
        )
        .await?
    else {
        return Ok(());
    };
    shared
        .events
        .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
            receipt.task,
        )));
    shared
        .events
        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
            &receipt.feature,
        )));
    Ok(())
}

/// Approves the latest brief version, resolves any pending brief task, and opens
/// the `"workflow"` Human Task awaiting `feature.apply_workflow` + `feature.start`.
pub(crate) async fn approve_brief_version(
    shared: &EngineShared,
    feature_id: &str,
    version: u32,
) -> Result<BriefVersion, EngineError> {
    let started = shared
        .store
        .get_feature(feature_id)
        .await?
        .workflow_started_at
        .is_some();
    let planning = started
        && shared
            .store
            .get_feature_brief(feature_id, None)
            .await?
            .is_some_and(|brief| brief.approved_at.is_none());
    if planning {
        return Err(EngineError::InvalidState(
            "en esta task el brief se aprueba junto con el plan".to_owned(),
        ));
    }
    let receipt = match shared
        .store
        .approve_brief_for_start(feature_id, version, Some(&shared.redactor))
        .await
    {
        Ok(receipt) => receipt,
        Err(store::StoreError::BriefVersionStale(msg)) => {
            return Err(EngineError::BriefVersionStale(msg));
        }
        Err(store::StoreError::NotFound(msg)) => return Err(EngineError::NotFound(msg)),
        Err(other) => return Err(EngineError::Store(other)),
    };

    if let Some(resolved) = receipt.resolved_task {
        shared.events.publish(FeatureNotification::TaskResolved {
            task: task_record_to_protocol(resolved.task),
            feature_status: core_status_to_protocol(resolved.feature_status),
            remaining_pending_tasks: resolved.remaining_pending_tasks,
        });
    }
    if let Some(cancelled) = receipt.cancelled_task {
        shared.events.publish(FeatureNotification::TaskResolved {
            task: task_record_to_protocol(cancelled.task),
            feature_status: core_status_to_protocol(cancelled.feature_status),
            remaining_pending_tasks: cancelled.remaining_pending_tasks,
        });
    }
    if let Some(task) = receipt.opened_workflow_task {
        shared
            .events
            .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
                task,
            )));
        shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
    }

    let brief: Brief = serde_json::from_str(&receipt.brief.brief_json)?;
    Ok(BriefVersion {
        version: receipt.brief.version,
        brief,
        created_at: receipt.brief.created_at,
        approved_at: receipt.brief.approved_at,
    })
}

enum SetterTurnOutcome {
    Valid(Box<Brief>),
    Invalid(Vec<String>),
    /// Silence ended the turn and closed its session.
    TimedOut(Vec<String>),
    Paused,
    Cancelled,
    Crashed,
}

#[allow(clippy::too_many_arguments)]
async fn execute_and_validate_setter_turn(
    shared: &EngineShared,
    feature_id: &str,
    setter_cycle: u32,
    provider: &Arc<dyn agents::AgentProvider>,
    model: Option<&str>,
    session: &SessionHandle,
    prompt: String,
    repo_names: &[String],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> SetterTurnOutcome {
    // A provider at its usage limit is waited for, never retried at once.
    loop {
        let provider_id = provider.id().to_owned();
        match crate::usage_limits::wait_out_limits(shared, feature_id, cmd_rx, || async {
            Ok(vec![crate::usage_limits::Candidate {
                provider: provider_id.clone(),
                model: None,
            }])
        })
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(crate::usage_limits::Halted::Paused)) => return SetterTurnOutcome::Paused,
            Ok(Err(crate::usage_limits::Halted::Cancelled)) => {
                let _ = provider.close(session.clone()).await;
                return SetterTurnOutcome::Cancelled;
            }
            Err(e) => return SetterTurnOutcome::Invalid(vec![e.to_string()]),
        }
        let attempt = one_setter_turn(
            shared,
            feature_id,
            setter_cycle,
            provider,
            model,
            session,
            prompt.clone(),
            repo_names,
            cmd_rx,
        )
        .await;
        if let Some(outcome) = attempt {
            return outcome;
        }
    }
}

/// One provider turn of the Setter. `None` when it reached a usage limit.
#[allow(clippy::too_many_arguments)]
async fn one_setter_turn(
    shared: &EngineShared,
    feature_id: &str,
    setter_cycle: u32,
    provider: &Arc<dyn agents::AgentProvider>,
    model: Option<&str>,
    session: &SessionHandle,
    prompt: String,
    repo_names: &[String],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Option<SetterTurnOutcome> {
    let mut input = TurnInput::new(prompt);
    input.output_schema = Some(setter_output_schema());

    // The Setter takes an agent slot like any other role.
    let _slot = match crate::work_queue::acquire_slot(
        shared,
        crate::work_queue::WorkKind::Agent,
        feature_id,
        cmd_rx,
    )
    .await
    {
        Ok(crate::work_queue::SlotOutcome::Granted(permit)) => permit,
        Ok(crate::work_queue::SlotOutcome::Paused) => return Some(SetterTurnOutcome::Paused),
        Ok(crate::work_queue::SlotOutcome::Cancelled) => {
            let _ = provider.close(session.clone()).await;
            return Some(SetterTurnOutcome::Cancelled);
        }
        Err(e) => return Some(SetterTurnOutcome::Invalid(vec![e.to_string()])),
    };
    let mut stream = match crate::turn_watch::WatchedTurn::start(
        shared,
        feature_id,
        SETTER_STEP,
        "workspace",
        Arc::clone(provider),
        session,
        input,
    )
    .await
    {
        Ok(s) => s,
        Err(e) => return Some(SetterTurnOutcome::Invalid(vec![e.to_string()])),
    };
    let _agent_turn =
        crate::engine_handle::AgentTurnGuard::start(Arc::clone(&shared.agent_turns), feature_id);
    let turn_started = std::time::Instant::now();

    let mut final_text = String::new();
    let mut structured_output: Option<Value> = None;
    let mut usage = crate::review_model::UsageAccumulator::default();

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                match maybe_cmd {
                    Some(RunnerCommand::Cancel) | None => {
                        let _ = provider.interrupt_turn(session).await;
                        stream.stop().await;
                        let _ = provider.close(session.clone()).await;
                        return Some(SetterTurnOutcome::Cancelled);
                    }
                    Some(RunnerCommand::Pause) => {
                        let _ = provider.interrupt_turn(session).await;
                        stream.stop().await;
                        return Some(SetterTurnOutcome::Paused);
                    }
                    Some(RunnerCommand::Resume | RunnerCommand::TaskResolved { .. } | RunnerCommand::BriefMessage { .. }) => {}
                }
            }
            maybe_item = stream.next() => {
                let Some(item) = maybe_item else {
                    stream.flush().await;
                    break;
                };
                match item {
                    Ok(ev) => {
                        stream.record(&ev).await;
                        match ev {
                            AgentEvent::Message {
                                text,
                                structured_output: so,
                                ..
                            } => {
                                if !text.is_empty() {
                                    final_text = text;
                                }
                                if so.is_some() {
                                    structured_output = so;
                                }
                            }
                            AgentEvent::TurnCompleted {
                                final_text: ft,
                                structured_output: so,
                                ..
                            } => {
                                if !ft.is_empty() {
                                    final_text = ft;
                                }
                                if so.is_some() {
                                    structured_output = so;
                                }
                                break;
                            }
                            AgentEvent::TurnFailed {
                                error_class,
                                message,
                                reset_at,
                                ..
                            } => {
                                if error_class == agents::ErrorClass::RateLimit {
                                    shared.usage_limits.record(
                                        provider.id(),
                                        reset_at.as_deref(),
                                        shared.clock.now_ms(),
                                    );
                                    return None;
                                }
                                if stream.timed_out() {
                                    return Some(SetterTurnOutcome::TimedOut(vec![message]));
                                }
                                return Some(SetterTurnOutcome::Invalid(vec![message]));
                            }
                            AgentEvent::Usage {
                                input_tokens,
                                output_tokens,
                                cache_read_tokens,
                                cache_write_tokens,
                                cost_usd,
                            } => {
                                usage.observe(
                                    input_tokens,
                                    output_tokens,
                                    cache_read_tokens,
                                    cache_write_tokens,
                                    cost_usd,
                                );
                            }
                            _ => {}
                        }
                    }
                    Err(err) => {
                        stream.flush().await;
                        return Some(SetterTurnOutcome::Invalid(vec![err.to_string()]));
                    }
                }
            }
        }
    }

    if shared.should_crash(&CrashPoint::MidAgentTurnBeforeCheckoutGuard {
        step_id: SETTER_STEP.to_owned(),
        cycle: setter_cycle,
    }) {
        return Some(SetterTurnOutcome::Crashed);
    }

    let elapsed_ms = i64::try_from(turn_started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let _ = shared
        .store
        .upsert_performance(&store::review_state::NewPerformance {
            feature_id: feature_id.to_owned(),
            execution_key: format!("setter:{}:{setter_cycle}", provider.id()),
            run_key: String::new(),
            step_id: SETTER_STEP.to_owned(),
            provider: provider.id().to_owned(),
            model: model.map(str::to_owned),
            role: "setter".to_owned(),
            repo_id: None,
            task_id: None,
            change_kind: None,
            cycles: setter_cycle,
            execution_ms: Some(elapsed_ms),
            input_tokens: usage.input_tokens.and_then(|n| i64::try_from(n).ok()),
            output_tokens: usage.output_tokens.and_then(|n| i64::try_from(n).ok()),
            cache_read_tokens: usage.cache_read_tokens.and_then(|n| i64::try_from(n).ok()),
            cache_write_tokens: usage.cache_write_tokens.and_then(|n| i64::try_from(n).ok()),
            cost_usd: usage.cost_usd,
        })
        .await;
    match validate_brief_output(structured_output.as_ref(), &final_text, repo_names) {
        Ok(brief) => Some(SetterTurnOutcome::Valid(Box::new(brief))),
        Err(errs) => Some(SetterTurnOutcome::Invalid(errs)),
    }
}

fn resolve_setter_working_dir(
    root_path: &Option<String>,
    repos: &[Repository],
    shared: &EngineShared,
) -> PathBuf {
    if let Some(root) = root_path {
        let p = PathBuf::from(root);
        if p.is_dir() {
            return p;
        }
    }
    if let Some(first) = repos.first() {
        let p = PathBuf::from(&first.path);
        if p.is_dir() {
            return p;
        }
    }
    shared.git_config.worktrees_root.clone()
}

fn build_initial_setter_prompt(
    feature: &Feature,
    repos: &[Repository],
    attachments: &[store::FeatureAttachmentRecord],
    conversation: Option<&str>,
) -> String {
    let mut out = format!(
        "# Feature Request\n\n- ID: {}\n- Title: {}\n- Description:\n{}\n\n# Workspace Repositories\n",
        feature.readable_id, feature.title, feature.description
    );
    for repo in repos {
        out.push_str(&format!(
            "- {} (path: {}, stack: {})\n",
            repo.name, repo.path, repo.stack
        ));
    }
    if !attachments.is_empty() {
        out.push_str("\n# Attachments\n");
        for att in attachments {
            out.push_str(&format!(
                "- [{}] {} -> {}\n",
                att.kind.as_str(),
                att.name,
                att.location
            ));
        }
    }
    if let Some(conversation) = conversation {
        out.push_str(&format!(
            "\n# Conversation Before the Request\n\nThe user talked about this with an agent before creating the request. Use it as context; the request above wins if they disagree.\n\n{conversation}\n"
        ));
    }
    out.push_str("\nAnalyze the workspace in read-only mode and return the structured Brief JSON.");
    out
}

fn build_followup_setter_prompt(
    feature: &Feature,
    current_brief_json: Option<&str>,
    feedback: &str,
) -> String {
    let current = current_brief_json.unwrap_or("{}");
    format!(
        "# User Clarification / Adjustment for {} ({})\n\n{}\n\n# Current Brief\n\n```json\n{current}\n```\n\nProduce exactly one new Brief JSON that incorporates the accepted adjustment. Return ONLY valid Brief JSON.",
        feature.readable_id, feature.title, feedback
    )
}

pub(crate) async fn block_feature_with_technical_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &str,
    reason: &str,
) -> Result<(), EngineError> {
    let logical_key = format!("technical:{step}");
    block_feature_with_keyed_technical_task(shared, feature_id, step, &logical_key, reason).await
}

/// Blocks the feature from any live status (including `waiting_for_user`) in one
/// store transaction: pending Human Tasks are cancelled, the feature lands in
/// `blocked`, and the `technical_block` task for `logical_key` is created or reused.
pub(crate) async fn block_feature_with_keyed_technical_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &str,
    logical_key: &str,
    reason: &str,
) -> Result<(), EngineError> {
    let safe_reason = shared.redactor.redact(reason);
    let receipt = shared
        .store
        .block_feature_with_technical_task(
            feature_id,
            step,
            logical_key,
            &safe_reason,
            Some(&shared.redactor),
        )
        .await?;

    for cancelled in receipt.cancelled_tasks {
        shared.events.publish(FeatureNotification::TaskResolved {
            task: task_record_to_protocol(cancelled.task),
            feature_status: core_status_to_protocol(CoreFeatureStatus::Blocked),
            remaining_pending_tasks: 0,
        });
    }
    if receipt.status_changed {
        shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
    }
    shared
        .events
        .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
            receipt.task,
        )));
    Ok(())
}

pub(crate) fn core_status_to_protocol(status: CoreFeatureStatus) -> FeatureStatus {
    match status {
        CoreFeatureStatus::Running => FeatureStatus::Running,
        CoreFeatureStatus::WaitingForUser => FeatureStatus::WaitingForUser,
        CoreFeatureStatus::Paused => FeatureStatus::Paused,
        CoreFeatureStatus::Blocked => FeatureStatus::Blocked,
        CoreFeatureStatus::Interrupted => FeatureStatus::Interrupted,
        CoreFeatureStatus::Completed => FeatureStatus::Completed,
        CoreFeatureStatus::Failed => FeatureStatus::Failed,
        CoreFeatureStatus::Cancelled => FeatureStatus::Cancelled,
    }
}

pub(crate) fn feature_to_summary(feature: &Feature) -> FeatureSummary {
    let status = CoreFeatureStatus::from_str(&feature.status)
        .map(core_status_to_protocol)
        .unwrap_or(FeatureStatus::Running);
    FeatureSummary {
        id: feature.id.clone(),
        workspace_id: feature.workspace_id.clone(),
        readable_id: feature.readable_id.clone(),
        title: feature.title.clone(),
        status,
        current_step: feature.current_step.clone(),
        created_at: feature.created_at.clone(),
        updated_at: feature.updated_at.clone(),
    }
}

pub(crate) fn task_record_to_protocol(record: store::HumanTaskRecord) -> HumanTaskItem {
    let kind = match record.kind {
        HumanTaskKind::Question => protocol::HumanTaskKind::Question,
        HumanTaskKind::Approval => protocol::HumanTaskKind::Approval,
        HumanTaskKind::Permission => protocol::HumanTaskKind::Permission,
        HumanTaskKind::MissingSetup => protocol::HumanTaskKind::MissingSetup,
        HumanTaskKind::ManualVerification => protocol::HumanTaskKind::ManualVerification,
        HumanTaskKind::DeliveryApproval => protocol::HumanTaskKind::DeliveryApproval,
        HumanTaskKind::TechnicalBlock => protocol::HumanTaskKind::TechnicalBlock,
    };
    let status = match record.status {
        kern_core::HumanTaskStatus::Pending => protocol::HumanTaskStatus::Pending,
        kern_core::HumanTaskStatus::Resolved => protocol::HumanTaskStatus::Resolved,
        kern_core::HumanTaskStatus::Cancelled => protocol::HumanTaskStatus::Cancelled,
    };
    HumanTaskItem {
        id: record.id,
        feature_id: record.feature_id,
        step: record.step,
        kind,
        title: record.title,
        instructions_md: record.instructions_md,
        options: record
            .options
            .into_iter()
            .map(|o| protocol::HumanTaskOption {
                id: o.id,
                label: o.label,
                description: o.description,
            })
            .collect(),
        expected_response: record.expected_response,
        status,
        response: record.response.map(|r| protocol::HumanTaskResponse {
            selected_option: r.selected_option,
            text: r.text,
            data: r.data,
        }),
        created_at: record.created_at,
        resolved_at: record.resolved_at,
    }
}

pub(crate) fn delivery_proposal_json(repos: &[Value]) -> Value {
    json!({ "repos": repos })
}
