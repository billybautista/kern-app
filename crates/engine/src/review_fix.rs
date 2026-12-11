//! The correction turn of a review with `fixes: small`.
//!
//! The Reviewer proposes; Kern decides from `git`. The correction stays only if
//! it changed nothing but the files of the findings it was asked to fix. The
//! checks run again afterwards because the delivery needs them on this code.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use agents::{
    AgentEvent, AgentRequestDecision, AgentRequestKind, AgentRequestResponse, PermissionMode,
    SessionRequest, TurnInput,
};
use git::{GitCli, WorktreeSnapshot, changed_paths, restore_snapshot, snapshot_worktree};
use kern_core::{EnvPolicy, HumanTaskKind, HumanTaskOption};
use protocol::FeatureEventKind;
use serde_json::{Value, json};
use store::{NewHumanTask, ReviewFixRecord, ReviewFixRef, ReviewFixStatus, WorktreeState};
use tokio::sync::mpsc;

use crate::checkout_guard::{
    ensure_persisted_baselines, format_outside_writes_reason, verify_against_baselines,
};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_runner::{
    InternalStepOutcome, RunnerCommand, TaskWaitOutcome, build_agent_instructions,
    emit_feature_event, persisted_halt,
};
use crate::feature_summary::{feature_to_summary, task_record_to_protocol};
use crate::review_flow::SmallFinding;
use crate::review_model::{UsageAccumulator, extract_json_object};
use crate::task_attempts::{FailureVerdict, judge_failure, start_unit};
use crate::usage_limits::Halted;
use crate::workflow_model::{AgentDef, Step};

/// One repository of one run of a review step.
pub(crate) struct FixRun<'a> {
    pub step: &'a Step,
    pub agent: &'a AgentDef,
    pub cycle: u32,
    pub execution_key: &'a str,
    pub repo_id: &'a str,
}

enum Turn {
    Answered {
        text: String,
        structured: Option<Value>,
    },
    Failed(String),
    /// The provider is at its usage limit: try again after the reset.
    Limit,
    Halted(InternalStepOutcome),
}

fn fixed_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["fixed"],
        "properties": {
            "fixed": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn fix_prompt(findings: &[SmallFinding]) -> String {
    let mut out = String::from(
        "# Fix your small findings\n\nYou may now edit this worktree. Correct only the findings below, editing only their files. Change them with the file editing tools: commands are not allowed. Do not create, move or delete other files, and do not commit. If one of them turns out to need anything else, leave it alone.\n\n",
    );
    for finding in findings {
        let observation = &finding.observation;
        out.push_str(&format!(
            "- id={} file={}:{} title={}\n  detail={}\n  recommendation={}\n",
            observation.finding_id,
            finding.file,
            observation.line,
            observation.title,
            observation.detail,
            observation.recommendation
        ));
    }
    out.push_str("\nReturn ONLY JSON {\"fixed\":[\"<id>\"]} with the ids you corrected.\n");
    out
}

async fn ask_permission(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    title: String,
    details: Option<String>,
) -> Result<String, EngineError> {
    let option = |id: &str, label: &str| HumanTaskOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    };
    let created = shared
        .store
        .create_human_task_with_key(
            NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step_id.to_owned(),
                kind: HumanTaskKind::Permission,
                title,
                instructions_md: details.unwrap_or_default(),
                options: vec![option("approve", "Permitir"), option("deny", "Denegar")],
                expected_response: "Responder al pedido del agente.".to_owned(),
            },
            None,
            Some(&shared.redactor),
        )
        .await?;
    let id = created.task.id.clone();
    shared
        .events
        .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
            created.task,
        )));
    shared
        .events
        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
            &created.feature,
        )));
    Ok(id)
}

/// Cancels the permission requests of the step that nobody will read.
async fn drop_requests(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
) -> Result<(), EngineError> {
    while let Some(task) = shared.store.find_pending_task(feature_id, step_id).await? {
        if task.kind != HumanTaskKind::Permission {
            break;
        }
        shared
            .store
            .cancel_human_task(&task.id, Some(&shared.redactor))
            .await?;
    }
    Ok(())
}

/// Whether a request is for something a correction never does. A provider that
/// does not name its tool leaves the answer to the user: the diff is checked anyway.
fn is_outside_findings(payload: &Value, worktree: &Path, findings: &[SmallFinding]) -> bool {
    let Some(tool) = payload.get("tool_name").and_then(Value::as_str) else {
        return false;
    };
    let target = payload.pointer("/input/file_path").and_then(Value::as_str);
    let (true, Some(target)) = (matches!(tool, "Write" | "Edit" | "MultiEdit"), target) else {
        return true;
    };
    let target = Path::new(target);
    let real_root = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    let relative = target
        .strip_prefix(worktree)
        .or_else(|_| target.strip_prefix(&real_root))
        .unwrap_or(target);
    !findings
        .iter()
        .any(|finding| Path::new(&finding.file) == relative)
}

/// Which findings the correction fixed, or why all of it has to be undone.
fn judge_correction(
    before: &WorktreeSnapshot,
    after: &WorktreeSnapshot,
    changed: &[String],
    findings: &[SmallFinding],
    claimed: &[String],
) -> Result<Vec<String>, String> {
    if before.head != after.head {
        return Err("La corrección creó commits.".to_owned());
    }
    let allowed: BTreeSet<&str> = findings.iter().map(|item| item.file.as_str()).collect();
    let outside: Vec<&str> = changed
        .iter()
        .map(String::as_str)
        .filter(|path| !allowed.contains(path))
        .collect();
    if !outside.is_empty() {
        return Err(format!(
            "La corrección tocó archivos fuera de los hallazgos: {}",
            outside.join(", ")
        ));
    }
    // A claim counts only when git shows a change in the file of the finding.
    let fixed: Vec<String> = findings
        .iter()
        .filter(|item| {
            claimed.contains(&item.observation.finding_id) && changed.contains(&item.file)
        })
        .map(|item| item.observation.finding_id.clone())
        .collect();
    if fixed.is_empty() {
        return Err("La corrección no resolvió ningún hallazgo.".to_owned());
    }
    Ok(fixed)
}

/// Asks the Reviewer to correct its small findings of one repository and returns
/// the ids it fixed. `Err` is the outcome that stops the review step.
pub(crate) async fn fix_small_findings(
    shared: &EngineShared,
    feature_id: &str,
    run: &FixRun<'_>,
    findings: &[SmallFinding],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Result<Vec<String>, InternalStepOutcome>, EngineError> {
    let key = ReviewFixRef {
        feature_id,
        repo_id: run.repo_id,
        step_id: &run.step.id,
        cycle: run.cycle,
        execution_key: run.execution_key,
    };
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let Some(worktree) = shared
        .store
        .list_feature_worktrees(feature_id)
        .await?
        .into_iter()
        .find(|item| item.repo_id == run.repo_id && item.state == WorktreeState::Active)
    else {
        return Ok(Ok(Vec::new()));
    };
    let path = PathBuf::from(worktree.path);
    let git = GitCli::new(shared.git_config.clone());

    match shared.store.get_review_fix(key).await? {
        Some(record) if record.status == ReviewFixStatus::Applied => {
            return Ok(Ok(record.fixed));
        }
        Some(record) if record.status == ReviewFixStatus::Discarded => {
            return Ok(Ok(Vec::new()));
        }
        // Kern stopped in the middle: what that turn left is not trusted.
        Some(record) => {
            let before = WorktreeSnapshot {
                head: record.head_sha,
                tree: record.tree,
            };
            restore_snapshot(&git, &path, &before).await?;
            // Nor can its pending requests be answered: that session is gone.
            drop_requests(shared, feature_id, &run.step.id).await?;
        }
        None => {}
    }

    let baselines = ensure_persisted_baselines(
        shared,
        feature_id,
        &run.step.id,
        run.cycle,
        &ws.repositories,
    )
    .await?;
    loop {
        let model = match start_unit(shared, feature_id, cmd_rx, run.agent, None).await? {
            Ok(model) => model,
            Err(Halted::Cancelled) => return Ok(Err(InternalStepOutcome::Cancelled)),
            Err(Halted::Paused) => return Ok(Err(InternalStepOutcome::Paused)),
        };
        let Some(provider) = shared.providers.get(&model.provider) else {
            return Ok(Ok(Vec::new()));
        };
        let slot = match crate::work_queue::acquire_slot(
            shared,
            crate::work_queue::WorkKind::Agent,
            feature_id,
            cmd_rx,
        )
        .await?
        {
            crate::work_queue::SlotOutcome::Granted(permit) => {
                crate::work_queue::AgentSlot::held(feature_id, permit)
            }
            crate::work_queue::SlotOutcome::Paused => {
                return Ok(Err(InternalStepOutcome::Paused));
            }
            crate::work_queue::SlotOutcome::Cancelled => {
                return Ok(Err(InternalStepOutcome::Cancelled));
            }
        };
        if let Some(halt) = persisted_halt(shared, feature_id).await? {
            return Ok(Err(halt));
        }

        let before = snapshot_worktree(&git, &path).await?;
        let mut record = ReviewFixRecord {
            status: ReviewFixStatus::Running,
            head_sha: before.head.clone(),
            tree: before.tree.clone(),
            fixed: Vec::new(),
            reason: None,
        };
        shared.store.put_review_fix(key, &record).await?;

        let repo_section = match ws.repositories.iter().find(|repo| repo.id == run.repo_id) {
            Some(repo) => {
                agents::repo_context(&[crate::repo_brief(
                    repo,
                    path.clone(),
                    Some("you work here"),
                )])
                .await
            }
            None => String::new(),
        };
        let writable = vec![path.clone()];
        let request = SessionRequest {
            role: run.agent.id.clone(),
            working_dir: path.clone(),
            sandbox_profile: Some(shared.agent_filesystem_profile(
                &ws.repositories,
                &path,
                &writable,
            )?),
            writable_roots: writable,
            readable_roots: Vec::new(),
            permission_mode: PermissionMode::WorkspaceWrite,
            env_policy: EnvPolicy::with_allowed(crate::work_queue::PARALLELISM_VARS),
            env_overrides: {
                let mut overrides = crate::setup_flow::tools_env(&shared.data_dir);
                overrides.extend(shared.agent_parallelism());
                overrides
            },
            instructions: format!(
                "{}{}",
                build_agent_instructions(run.agent, &run.step.rules),
                shared.redactor.redact(&repo_section)
            ),
            output_schema: Some(fixed_schema()),
            model: model.model.clone(),
            effort: None,
            timeout: agents::DEFAULT_TURN_TIMEOUT,
            redactor: shared.redactor.clone(),
            skills: Vec::new(),
        };
        // The session that wrote the findings already read the code.
        let previous = shared
            .store
            .get_agent_session(feature_id, &run.agent.id, run.repo_id)
            .await?
            .filter(|session| session.provider == model.provider)
            .filter(|_| provider.capabilities().resume);
        let session = match previous {
            Some(previous) => match provider
                .resume_session(previous.session_id.clone(), request.clone())
                .await
            {
                Ok(session) => session,
                Err(_) => provider.open_session(request.clone()).await?,
            },
            None => provider.open_session(request.clone()).await?,
        };
        let started = Instant::now();
        let mut usage = UsageAccumulator::default();
        let turn = {
            let _agent_turn = crate::engine_handle::AgentTurnGuard::start(
                std::sync::Arc::clone(&shared.agent_turns),
                feature_id,
            );
            let mut input = TurnInput::new(fix_prompt(findings));
            input.output_schema = Some(fixed_schema());
            match crate::turn_watch::WatchedTurn::start(
                shared,
                feature_id,
                &run.step.id,
                run.repo_id,
                std::sync::Arc::clone(&provider),
                &session,
                input,
            )
            .await
            {
                Err(err) => Turn::Failed(err.to_string()),
                Ok(mut stream) => {
                    let mut text = String::new();
                    let mut structured = None;
                    loop {
                        tokio::select! {
                            command = cmd_rx.recv() => match command {
                                Some(RunnerCommand::Cancel) | None => {
                                    let _ = provider.interrupt_turn(&session).await;
                                    stream.stop().await;
                                    break Turn::Halted(InternalStepOutcome::Cancelled);
                                }
                                Some(RunnerCommand::Pause) => {
                                    let _ = provider.interrupt_turn(&session).await;
                                    stream.stop().await;
                                    break Turn::Halted(InternalStepOutcome::Paused);
                                }
                                Some(_) => {}
                            },
                            item = stream.next() => {
                                let event = match item {
                                    None => {
                                        stream.flush().await;
                                        break Turn::Answered { text, structured };
                                    }
                                    Some(Err(err)) => {
                                        stream.flush().await;
                                        break Turn::Failed(err.to_string());
                                    }
                                    Some(Ok(event)) => event,
                                };
                                stream.record(&event).await;
                                match event {
                                    // An edit of a finding's file is the user's to allow, like
                                    // any other write. Everything else is refused.
                                    AgentEvent::Request { request_id, kind, title, details, payload } => {
                                        let refused = kind != AgentRequestKind::Permission
                                            || is_outside_findings(&payload, &path, findings);
                                        let allowed = if refused {
                                            false
                                        } else {
                                            let task_id = ask_permission(shared, feature_id, &run.step.id, title, details).await?;
                                            match crate::work_queue::wait_for_user(shared, &task_id, cmd_rx, Some(&slot)).await? {
                                                TaskWaitOutcome::Resolved(task) => !matches!(
                                                    task.response.unwrap_or_default().selected_option.as_deref(),
                                                    Some("deny" | "reject")
                                                ),
                                                halted => {
                                                    let _ = provider.interrupt_turn(&session).await;
                                                    drop_requests(shared, feature_id, &run.step.id).await?;
                                                    break Turn::Halted(match halted {
                                                        TaskWaitOutcome::Cancelled => InternalStepOutcome::Cancelled,
                                                        _ => InternalStepOutcome::Paused,
                                                    });
                                                }
                                            }
                                        };
                                        stream
                                            .respond(
                                                AgentRequestResponse {
                                                    request_id,
                                                    decision: if allowed {
                                                        AgentRequestDecision::Approve
                                                    } else {
                                                        AgentRequestDecision::Deny
                                                    },
                                                    text: (!allowed).then(|| {
                                                        "En una corrección de review solo se editan los archivos de los hallazgos."
                                                            .to_owned()
                                                    }),
                                                    payload: None,
                                                },
                                            )
                                            .await?;
                                    }
                                    AgentEvent::Message { text: said, structured_output, .. } => {
                                        if !said.is_empty() {
                                            text = said;
                                        }
                                        structured = structured_output.or(structured);
                                    }
                                    AgentEvent::TurnCompleted { final_text, structured_output, .. } => {
                                        shared.usage_limits.note_success(&model.provider);
                                        shared.usage_limits.clear_start_failures(feature_id);
                                        if !final_text.is_empty() {
                                            text = final_text;
                                        }
                                        structured = structured_output.or(structured);
                                        break Turn::Answered { text, structured };
                                    }
                                    AgentEvent::TurnFailed { error_class, message, reset_at, .. } => {
                                        let verdict = judge_failure(
                                            shared,
                                            feature_id,
                                            None,
                                            run.agent,
                                            &model.provider,
                                            error_class,
                                            reset_at.as_deref(),
                                        )
                                        .await?;
                                        break if matches!(verdict, FailureVerdict::Wait) {
                                            Turn::Limit
                                        } else {
                                            Turn::Failed(message)
                                        };
                                    }
                                    AgentEvent::UsageWarning { reset_at } => {
                                        shared.usage_limits.record_warning(
                                            &model.provider,
                                            reset_at.as_deref(),
                                            shared.clock.now_ms(),
                                        );
                                    }
                                    AgentEvent::Usage {
                                        input_tokens,
                                        output_tokens,
                                        cache_read_tokens,
                                        cache_write_tokens,
                                        cost_usd,
                                    } => usage.observe(
                                        input_tokens,
                                        output_tokens,
                                        cache_read_tokens,
                                        cache_write_tokens,
                                        cost_usd,
                                    ),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        };
        drop(slot);
        if let Err(err) = provider.close(session).await {
            tracing::warn!(feature_id = %feature_id, error = %err, "review fix session did not close");
        }
        record_usage(shared, feature_id, run, &model, &usage, started).await?;

        let outside = verify_against_baselines(&git, &baselines).await;
        if !outside.is_empty() {
            restore_snapshot(&git, &path, &before).await?;
            shared.store.delete_review_fix(key).await?;
            return Ok(Err(InternalStepOutcome::Blocked {
                reason: format_outside_writes_reason(&outside),
            }));
        }
        let verdict = match turn {
            Turn::Halted(halt) => {
                restore_snapshot(&git, &path, &before).await?;
                shared.store.delete_review_fix(key).await?;
                return Ok(Err(halt));
            }
            Turn::Limit => {
                restore_snapshot(&git, &path, &before).await?;
                shared.store.delete_review_fix(key).await?;
                continue;
            }
            Turn::Failed(message) => Err(format!("El turno de corrección falló: {message}")),
            Turn::Answered { text, structured } => {
                let claimed: Vec<String> = extract_json_object(structured.as_ref(), &text, "fixed")
                    .ok()
                    .and_then(|value| serde_json::from_value(value.get("fixed")?.clone()).ok())
                    .unwrap_or_default();
                let after = snapshot_worktree(&git, &path).await?;
                let changed = changed_paths(&git, &path, &before, &after).await?;
                judge_correction(&before, &after, &changed, findings, &claimed)
                    .map(|fixed| (fixed, changed))
            }
        };
        let event = match verdict {
            Ok((fixed, files)) => {
                record.status = ReviewFixStatus::Applied;
                record.fixed = fixed.clone();
                json!({ "result": "applied", "findings": fixed, "files": files })
            }
            Err(reason) => {
                restore_snapshot(&git, &path, &before).await?;
                let reason = shared.redactor.redact(&reason);
                record.status = ReviewFixStatus::Discarded;
                record.reason = Some(reason.clone());
                json!({ "result": "discarded", "reason": reason })
            }
        };
        shared.store.put_review_fix(key, &record).await?;
        let mut payload = event;
        payload["repoId"] = json!(run.repo_id);
        payload["stepId"] = json!(run.step.id);
        payload["cycle"] = json!(run.cycle);
        emit_feature_event(shared, feature_id, FeatureEventKind::ReviewFix, payload).await?;
        return Ok(Ok(record.fixed));
    }
}

async fn record_usage(
    shared: &EngineShared,
    feature_id: &str,
    run: &FixRun<'_>,
    model: &crate::task_attempts::UnitModel,
    usage: &UsageAccumulator,
    started: Instant,
) -> Result<(), EngineError> {
    let signed = |value: Option<u64>| value.and_then(|n| i64::try_from(n).ok());
    let steps = shared.store.list_feature_steps(feature_id).await?;
    shared
        .store
        .upsert_performance(&store::review_state::NewPerformance {
            feature_id: feature_id.to_owned(),
            execution_key: format!(
                "review_fix:{}:{}:{}:{}:{}",
                run.agent.id, run.repo_id, run.step.id, run.cycle, run.execution_key
            ),
            run_key: run.execution_key.to_owned(),
            step_id: run.step.id.clone(),
            provider: model.provider.clone(),
            model: model.model.clone(),
            role: run.agent.id.clone(),
            repo_id: Some(run.repo_id.to_owned()),
            task_id: None,
            change_kind: crate::review_flow::change_kind_from_steps(&steps),
            cycles: run.cycle,
            execution_ms: i64::try_from(started.elapsed().as_millis()).ok(),
            input_tokens: signed(usage.input_tokens),
            output_tokens: signed(usage.output_tokens),
            cache_read_tokens: signed(usage.cache_read_tokens),
            cache_write_tokens: signed(usage.cache_write_tokens),
            cost_usd: usage.cost_usd,
        })
        .await?;
    Ok(())
}
