//! Delegated commands the Developer asks Kern to run.
//!
//! Kern decides whether a command may see project variables, must be deferred
//! as a manual check, or can be retried outside the sandbox with no secrets.
//! The provider is told the redacted result and does not run the command again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use agents::{AgentRequestDecision, AgentRequestResponse};
use kern_core::{
    HumanTaskKind, HumanTaskOption, HumanTaskStatus, RedactorBuilder, parse_dotenv_values,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use store::{CriterionEvidenceRecord, DelegatedCommandRecord, new_row_id};
use tokio::sync::mpsc;
use verify::{CancelToken, ShellRequest, run_shell};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::feature_runner::{RunnerCommand, TaskWaitOutcome};
use crate::work_queue::{AgentSlot, Halt, run_heavy, wait_for_user};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const IMPLEMENT: &str = "implement";
const APPROVE_ONCE: &str = "approve_once";
const APPROVE_FEATURE: &str = "approve_feature";
/// Variables that can name the project's database, in order of preference.
/// Starts the answer a developer gets when the Tech Lead settled the question.
pub(crate) const TECH_LEAD_MARK: &str = "(Tech Lead) ";
pub const DATABASE_HOST_VARS: [&str; 4] = ["DATABASE_URL", "DATABASE_HOST", "DB_HOST", "PGHOST"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernCommand {
    pub request_id: String,
    pub purpose: String,
    pub command: String,
    pub variables: Vec<String>,
    pub criteria: Vec<String>,
    pub sandbox_blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualCheck {
    pub criterion_id: String,
    pub steps: Vec<String>,
    pub expected: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandIntent {
    Manual,
    AskPermission,
    Reject,
    RunWithoutEnv,
}

pub enum FollowUp {
    Continue(AgentRequestResponse),
    HaltPaused,
    HaltCancelled,
}

pub fn classify_command(
    purpose: &str,
    command: &str,
    variables: &[String],
    sandbox_blocked: bool,
) -> CommandIntent {
    match purpose {
        "verify" | "sandbox" if !variables.is_empty() => CommandIntent::Manual,
        IMPLEMENT if !variables.is_empty() || command_exposes(command) => {
            CommandIntent::AskPermission
        }
        "sandbox" if sandbox_blocked && !command_exposes(command) => CommandIntent::RunWithoutEnv,
        "sandbox" if sandbox_blocked => CommandIntent::AskPermission,
        _ => CommandIntent::Reject,
    }
}

// This check selects a permission flow, never authorizes access to project
// variables. Scripts and indirect invocations remain confined even on retry.
pub fn command_exposes(command: &str) -> bool {
    command.contains(['$', '`'])
        || command
            .split(|ch: char| {
                ch.is_whitespace() || matches!(ch, '"' | '\'' | ';' | '(' | ')' | '&' | '|')
            })
            .any(|token| {
                token.contains("://")
                    || matches!(
                        token.rsplit('/').next(),
                        Some(
                            "env"
                                | "printenv"
                                | "export"
                                | "set"
                                | "declare"
                                | "typeset"
                                | "curl"
                                | "wget"
                                | "nc"
                                | "ssh"
                                | "scp"
                        )
                    )
            })
}

pub fn output_is_sandbox_block(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("openpty")
        || lower.contains("eperm")
        || lower.contains("operation not permitted")
}

pub fn parse_kern_command(request_id: &str, payload: &Value) -> Option<KernCommand> {
    let body = payload.get("kern").unwrap_or(payload);
    let type_name = body.get("type").and_then(Value::as_str).unwrap_or("");
    if type_name != "kern.command" && body.get("command").is_none() {
        return None;
    }
    if type_name != "kern.command"
        && body.get("purpose").is_none()
        && !body.get("sandboxBlocked").is_some()
    {
        return None;
    }
    let command = body.get("command").and_then(Value::as_str)?.to_owned();
    if command.trim().is_empty() {
        return None;
    }
    Some(KernCommand {
        request_id: body
            .get("requestId")
            .and_then(Value::as_str)
            .unwrap_or(request_id)
            .to_owned(),
        purpose: body
            .get("purpose")
            .and_then(Value::as_str)
            .unwrap_or(IMPLEMENT)
            .to_owned(),
        command,
        variables: string_list(body.get("variables")),
        criteria: string_list(body.get("criteria")),
        sandbox_blocked: body
            .get("sandboxBlocked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub fn parse_structured_commands(value: &Value) -> Vec<KernCommand> {
    let mut out = Vec::new();
    if let Some(command) = parse_kern_command("structured", value) {
        out.push(command);
    }
    if let Some(requests) = value.get("requests").and_then(Value::as_array) {
        for (index, item) in requests.iter().enumerate() {
            let mut wrapped = item.clone();
            if wrapped.get("type").is_none()
                && let Some(object) = wrapped.as_object_mut()
            {
                object.insert("type".to_owned(), Value::String("kern.command".to_owned()));
            }
            if let Some(command) = parse_kern_command(&format!("structured-{index}"), &wrapped) {
                out.push(command);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeveloperQuestion {
    pub id: String,
    pub question: String,
    pub why: String,
    /// What the agent proposed: `false` when it can go on without the answer.
    pub blocking: bool,
    /// What the agent does meanwhile, when it can go on.
    pub assumption: String,
}

impl DeveloperQuestion {
    /// Kern decides: a question waits for the answer unless the agent can go
    /// on and said what it assumes meanwhile. Without an assumption there is
    /// nothing to go on with.
    pub fn waits_for_answer(&self) -> bool {
        self.blocking || self.assumption.is_empty()
    }
}

/// Starts the line of a side question that says what Kern goes on with.
pub(crate) const ASSUMPTION_MARK: &str = "**Mientras tanto, se sigue con:** ";

pub fn parse_questions(value: &Value) -> Vec<DeveloperQuestion> {
    let text = |item: &Value, key: &str| {
        item.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    value
        .get("questions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| DeveloperQuestion {
            id: text(item, "id"),
            question: item
                .as_str()
                .map(|question| question.trim().to_owned())
                .unwrap_or_else(|| text(item, "question")),
            why: text(item, "why"),
            blocking: item
                .get("blocking")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            assumption: text(item, "assumption"),
        })
        .filter(|item| !item.question.is_empty())
        .collect()
}

/// Leaves `question` to the user without stopping the feature. Asking the
/// same question again, in this turn or a later one, leaves no second task.
pub async fn leave_side_question(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    question: &DeveloperQuestion,
) -> Result<(), EngineError> {
    let identity = serde_json::to_vec(&(step_id, &question.question))?;
    let logical_key = format!("side-question:{}", hex::encode(Sha256::digest(identity)));
    if shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let instructions = if question.why.is_empty() {
        format!("{ASSUMPTION_MARK}{}", question.assumption)
    } else {
        format!(
            "{}\n\n{ASSUMPTION_MARK}{}",
            question.why, question.assumption
        )
    };
    let created = shared
        .store
        .create_side_task_with_key(
            store::NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step_id.to_owned(),
                kind: HumanTaskKind::Question,
                title: question.question.clone(),
                instructions_md: instructions,
                options: Vec::new(),
                expected_response: "Responder cuando puedas: la task no espera.".to_owned(),
            },
            &logical_key,
            Some(&shared.redactor),
        )
        .await?;
    shared
        .events
        .publish(crate::events::FeatureNotification::TaskCreated(
            crate::feature_summary::task_record_to_protocol(created.task),
        ));
    Ok(())
}

/// `body` with the questions still waiting on the side, so whoever merges
/// sees what was assumed.
pub(crate) fn with_side_questions(body: &str, questions: &[store::HumanTaskRecord]) -> String {
    if questions.is_empty() {
        return body.to_owned();
    }
    let mut text = format!(
        "{}\n\n## Preguntas sin responder\n\nNo frenaron la task: se siguió con el supuesto de cada una.\n",
        body.trim_end()
    );
    for question in questions {
        text.push_str(&format!("\n- {}", question.title));
        if let Some(assumption) = question
            .instructions_md
            .lines()
            .find_map(|line| line.strip_prefix(ASSUMPTION_MARK))
        {
            text.push_str(&format!(" Supuesto: {assumption}"));
        }
    }
    text
}

pub enum QuestionAnswer {
    Answered(String),
    Paused,
    Cancelled,
}

/// Asks the user and waits. `scope` names the turn, so a question repeated in a
/// later turn is asked again.
pub async fn ask_question(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    scope: &str,
    question: &DeveloperQuestion,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    slot: Option<&AgentSlot>,
) -> Result<QuestionAnswer, EngineError> {
    let identity = serde_json::to_vec(&(scope, &question.id, &question.question))?;
    let logical_key = format!("question-v2:{}", hex::encode(Sha256::digest(identity)));
    let task_id = match shared
        .store
        .find_task_by_logical_key(feature_id, &logical_key)
        .await?
        .filter(|task| task.status != HumanTaskStatus::Cancelled)
    {
        Some(existing) => existing.id,
        None => {
            // The Tech Lead answers what the plan and the repository settle; what is
            // the user's to decide still reaches them. The exchange stays on the board.
            if let Some(answer) =
                crate::tech_lead_answers::ask(shared, feature_id, step_id, question).await
            {
                let text = format!("{TECH_LEAD_MARK}{answer}");
                let created = shared
                    .store
                    .create_side_task_with_key(
                        store::NewHumanTask {
                            feature_id: feature_id.to_owned(),
                            step: step_id.to_owned(),
                            kind: HumanTaskKind::Question,
                            title: question.question.clone(),
                            instructions_md: question.why.clone(),
                            options: Vec::new(),
                            expected_response: "Responder la pregunta del Developer.".to_owned(),
                        },
                        &logical_key,
                        Some(&shared.redactor),
                    )
                    .await?;
                shared
                    .events
                    .publish(crate::events::FeatureNotification::TaskCreated(
                        crate::feature_summary::task_record_to_protocol(created.task.clone()),
                    ));
                let resolved = shared
                    .store
                    .respond_human_task(
                        &created.task.id,
                        kern_core::HumanTaskResponse {
                            selected_option: None,
                            text: Some(text.clone()),
                            data: None,
                        },
                        Some(&shared.redactor),
                    )
                    .await?;
                shared
                    .events
                    .publish(crate::events::FeatureNotification::TaskResolved {
                        task: crate::feature_summary::task_record_to_protocol(resolved.task),
                        feature_status: crate::feature_summary::core_status_to_protocol(
                            resolved.feature_status,
                        ),
                        remaining_pending_tasks: resolved.remaining_pending_tasks,
                    });
                return Ok(QuestionAnswer::Answered(text));
            }
            let created = shared
                .store
                .create_human_task_with_key(
                    store::NewHumanTask {
                        feature_id: feature_id.to_owned(),
                        step: step_id.to_owned(),
                        kind: HumanTaskKind::Question,
                        title: question.question.clone(),
                        instructions_md: question.why.clone(),
                        options: Vec::new(),
                        expected_response: "Responder la pregunta del Developer.".to_owned(),
                    },
                    Some(&logical_key),
                    Some(&shared.redactor),
                )
                .await?;
            shared
                .events
                .publish(crate::events::FeatureNotification::TaskCreated(
                    crate::feature_summary::task_record_to_protocol(created.task.clone()),
                ));
            shared
                .events
                .publish(crate::events::FeatureNotification::FeatureUpdated(
                    crate::feature_summary::feature_to_summary(&created.feature),
                ));
            created.task.id
        }
    };
    Ok(match wait_for_user(shared, &task_id, cmd_rx, slot).await? {
        TaskWaitOutcome::Resolved(task) => {
            let response = task.response.unwrap_or_default();
            QuestionAnswer::Answered(
                response
                    .text
                    .or(response.selected_option)
                    .unwrap_or_else(|| "(sin respuesta)".to_owned()),
            )
        }
        TaskWaitOutcome::Paused => QuestionAnswer::Paused,
        TaskWaitOutcome::Cancelled => QuestionAnswer::Cancelled,
    })
}

pub fn parse_manual_checks(value: &Value) -> Vec<ManualCheck> {
    let Some(items) = value.get("manualChecks").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let criterion_id = item.get("criterionId").and_then(Value::as_str)?.to_owned();
            Some(ManualCheck {
                criterion_id,
                steps: string_list(item.get("steps")),
                expected: item
                    .get("expected")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                reason: item
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("necesita el entorno real")
                    .to_owned(),
            })
        })
        .collect()
}

/// Handles one delegated command and answers with the id the agent used.
///
/// Agents reuse ids such as `r1` across repositories and cycles. A stored row is
/// replayed only when it belongs to this same request.
#[allow(clippy::too_many_arguments)]
pub async fn handle_kern_command(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    worktree: &Path,
    env_files: &[String],
    command: &KernCommand,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    slot: Option<&AgentSlot>,
) -> Result<FollowUp, EngineError> {
    let mut durable = command.clone();
    if let Some(row) = shared
        .store
        .get_delegated_command(feature_id, &command.request_id)
        .await?
        && (row.repo_id != repo_id
            || row.step_id != step_id
            || row.cycle != cycle
            || row.command != command.command
            || row.purpose != command.purpose
            || row.variable_names_json != serde_json::to_string(&command.variables)?
            || row.criteria_json != serde_json::to_string(&command.criteria)?)
    {
        let identity = serde_json::to_vec(&(
            step_id,
            cycle,
            repo_id,
            &command.request_id,
            &command.command,
            &command.purpose,
            &command.variables,
            &command.criteria,
            command.sandbox_blocked,
        ))?;
        durable.request_id = format!("delegated-v2:{}", hex::encode(Sha256::digest(identity)));
    }
    let outcome = run_durable_command(
        shared, feature_id, step_id, cycle, repo_id, worktree, env_files, &durable, cmd_rx, slot,
    )
    .await?;
    Ok(match outcome {
        FollowUp::Continue(mut response) => {
            response.request_id.clone_from(&command.request_id);
            FollowUp::Continue(response)
        }
        halt => halt,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_durable_command(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    worktree: &Path,
    env_files: &[String],
    command: &KernCommand,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    slot: Option<&AgentSlot>,
) -> Result<FollowUp, EngineError> {
    if let Some(existing) = shared
        .store
        .get_delegated_command(feature_id, &command.request_id)
        .await?
    {
        match existing.status.as_str() {
            "running" => {
                return Ok(FollowUp::Continue(handled_response(
                    &command.request_id,
                    "uncertain",
                    None,
                    "El comando quedó con resultado incierto y no se vuelve a ejecutar.",
                )));
            }
            "executed" | "deferred" | "denied" => {
                return Ok(FollowUp::Continue(handled_response(
                    &command.request_id,
                    &existing.status,
                    existing.exit_code,
                    existing.output_text.as_deref().unwrap_or(""),
                )));
            }
            _ => {}
        }
    }

    let intent = classify_command(
        &command.purpose,
        &command.command,
        &command.variables,
        command.sandbox_blocked,
    );
    match intent {
        CommandIntent::Manual => {
            record_manual(shared, feature_id, step_id, cycle, repo_id, command, None).await?;
            persist_command(
                shared,
                feature_id,
                step_id,
                cycle,
                repo_id,
                command,
                "deferred",
                Some("manual"),
                None,
                Some(
                    "La prueba quedó como MANUAL. Seguí con el resto del plan; no hace falta el entorno para terminar."
                        .to_owned(),
                ),
                None,
            )
            .await?;
            Ok(FollowUp::Continue(handled_response(
                &command.request_id,
                "MANUAL",
                None,
                "Seguí con el resto del plan. La prueba quedó como MANUAL y se suma a la checklist después de los PRs. Si el brief o el plan no marcan el criterio como de entorno real, igual necesita un test que corra sin él.",
            )))
        }
        CommandIntent::AskPermission => {
            ask_and_maybe_run(
                shared, feature_id, step_id, cycle, repo_id, worktree, env_files, command, cmd_rx,
                slot,
            )
            .await
        }
        CommandIntent::Reject => Ok(FollowUp::Continue(handled_response(
            &command.request_id,
            "denied",
            None,
            "Kern solo ejecuta comandos de implementación con permiso puntual o reintentos por un bloqueo del sandbox.",
        ))),
        CommandIntent::RunWithoutEnv => {
            // The heavy slot covers the command; being paused in line leaves it unstarted.
            let ran = run_heavy(shared, feature_id, cmd_rx, async {
                mark_running(shared, feature_id, step_id, cycle, repo_id, command).await?;
                execute_command(shared, worktree, env_files, command, BTreeMap::new()).await
            })
            .await?;
            let output = match ran {
                Ok(output) => output?,
                Err(Halt::Paused) => return Ok(FollowUp::HaltPaused),
                Err(Halt::Cancelled) => return Ok(FollowUp::HaltCancelled),
            };
            persist_command(
                shared,
                feature_id,
                step_id,
                cycle,
                repo_id,
                command,
                "executed",
                Some("sandbox"),
                output.exit_code,
                Some(output.output.clone()),
                None,
            )
            .await?;
            Ok(FollowUp::Continue(handled_response(
                &command.request_id,
                "executed",
                output.exit_code,
                &output.output,
            )))
        }
    }
}

pub async fn record_manual_checks(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    checks: &[ManualCheck],
) -> Result<(), EngineError> {
    if checks.is_empty() {
        return Ok(());
    }
    let known = brief_criteria(shared, feature_id).await?;
    for check in checks
        .iter()
        .filter(|check| known.contains(&check.criterion_id))
    {
        shared
            .store
            .upsert_criterion_evidence(&CriterionEvidenceRecord {
                id: new_row_id(),
                feature_id: feature_id.to_owned(),
                criterion_id: check.criterion_id.clone(),
                repo_id: Some(repo_id.to_owned()),
                step_id: step_id.to_owned(),
                cycle,
                status: "MANUAL".to_owned(),
                steps_text: Some(check.steps.join("\n")),
                expected_text: Some(check.expected.clone()),
                reason: Some(check.reason.clone()),
                created_at: now_stamp(),
            })
            .await?;
    }
    Ok(())
}

async fn record_manual(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    command: &KernCommand,
    extra: Option<&ManualCheck>,
) -> Result<(), EngineError> {
    let known = brief_criteria(shared, feature_id).await?;
    let mut criteria: Vec<String> = command
        .criteria
        .iter()
        .filter(|id| known.contains(*id))
        .cloned()
        .collect();
    if criteria.is_empty() {
        criteria.push("General".to_owned());
    }
    for criterion_id in criteria {
        let (steps, expected, reason) = if let Some(check) = extra {
            (
                check.steps.join("\n"),
                check.expected.clone(),
                check.reason.clone(),
            )
        } else {
            (
                format!(
                    "Corré `{command}` con el entorno del proyecto.",
                    command = command.command
                ),
                "El comando termina con el resultado esperado del criterio.".to_owned(),
                "La prueba necesita el entorno real y Kern no la ejecuta durante el desarrollo."
                    .to_owned(),
            )
        };
        shared
            .store
            .upsert_criterion_evidence(&CriterionEvidenceRecord {
                id: new_row_id(),
                feature_id: feature_id.to_owned(),
                criterion_id,
                repo_id: Some(repo_id.to_owned()),
                step_id: step_id.to_owned(),
                cycle,
                status: "MANUAL".to_owned(),
                steps_text: Some(steps),
                expected_text: Some(expected),
                reason: Some(reason),
                created_at: now_stamp(),
            })
            .await?;
    }
    Ok(())
}

async fn brief_criteria(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<BTreeSet<String>, EngineError> {
    let Some(record) = shared.store.get_feature_brief(feature_id, None).await? else {
        return Ok(BTreeSet::new());
    };
    let brief: protocol::Brief = serde_json::from_str(&record.brief_json)?;
    Ok(brief
        .acceptance_criteria
        .into_iter()
        .map(|criterion| criterion.id)
        .collect())
}

#[allow(clippy::too_many_arguments)]
async fn ask_and_maybe_run(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    worktree: &Path,
    env_files: &[String],
    command: &KernCommand,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
    slot: Option<&AgentSlot>,
) -> Result<FollowUp, EngineError> {
    let values = load_named_env(env_files, &command.variables);
    let host = database_host(&values);
    let network = database_network(&values);
    let network_description = match network {
        Some((port, true)) => format!("TCP local en el puerto {port}"),
        Some((port, false)) => format!("TCP saliente en el puerto {port}"),
        None => "sin acceso a la red".to_owned(),
    };
    let identity = serde_json::to_vec(&(
        feature_id,
        repo_id,
        step_id,
        cycle,
        &command.request_id,
        &command.command,
        &command.purpose,
        &command.variables,
        &command.criteria,
        command.sandbox_blocked,
        &host,
        network,
    ))?;
    let logical_key = format!("delegated-v2:{}", hex::encode(Sha256::digest(identity)));
    // A command that could leak values always asks, whatever was granted before.
    let can_grant = command.purpose == IMPLEMENT && !command_exposes(&command.command);
    let granted = shared
        .store
        .command_grant_variables(feature_id, repo_id, &command.purpose)
        .await?;
    if can_grant
        && granted
            .as_ref()
            .is_some_and(|names| command.variables.iter().all(|name| names.contains(name)))
    {
        return run_approved(
            shared,
            feature_id,
            step_id,
            cycle,
            repo_id,
            worktree,
            env_files,
            command,
            values,
            APPROVE_FEATURE,
            logical_key,
            cmd_rx,
        )
        .await;
    }
    persist_command(
        shared,
        feature_id,
        step_id,
        cycle,
        repo_id,
        command,
        "pending",
        None,
        None,
        None,
        Some(logical_key.clone()),
    )
    .await?;
    let fence_width = command
        .command
        .split(|ch| ch != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(3.max(fence_width + 1));
    let instructions = format!(
        "Repositorio: {repo_id}\nPaso: {step_id} (ciclo {cycle})\nPropósito: {}\nComando:\n{fence}\n{}\n{fence}\nVariables: {}\nHost de la base: {host}\nRed: {network_description}",
        command.purpose,
        command.command,
        if command.variables.is_empty() {
            "(ninguna)".to_owned()
        } else {
            command.variables.join(", ")
        }
    );
    let task_id = ensure_permission_task(
        shared,
        feature_id,
        step_id,
        &logical_key,
        &command.command,
        &instructions,
        can_grant,
    )
    .await?;
    let response = match wait_for_user(shared, &task_id, cmd_rx, slot).await? {
        TaskWaitOutcome::Resolved(task) => task.response.unwrap_or_default(),
        TaskWaitOutcome::Paused => return Ok(FollowUp::HaltPaused),
        TaskWaitOutcome::Cancelled => return Ok(FollowUp::HaltCancelled),
    };
    let choice = response.selected_option.as_deref().unwrap_or("deny");
    if choice == APPROVE_FEATURE && can_grant {
        let mut names = granted.unwrap_or_default();
        names.extend(command.variables.iter().cloned());
        names.sort();
        names.dedup();
        shared
            .store
            .grant_command_purpose(feature_id, repo_id, &command.purpose, &names)
            .await?;
    } else if choice != APPROVE_ONCE {
        persist_command(
            shared,
            feature_id,
            step_id,
            cycle,
            repo_id,
            command,
            "denied",
            Some("deny"),
            None,
            Some("El usuario denegó el comando.".to_owned()),
            Some(logical_key),
        )
        .await?;
        return Ok(FollowUp::Continue(AgentRequestResponse {
            request_id: command.request_id.clone(),
            decision: AgentRequestDecision::Deny,
            text: Some("El usuario denegó el comando.".to_owned()),
            payload: Some(json!({ "kernHandled": false })),
        }));
    }
    run_approved(
        shared,
        feature_id,
        step_id,
        cycle,
        repo_id,
        worktree,
        env_files,
        command,
        values,
        choice,
        logical_key,
        cmd_rx,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_approved(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    worktree: &Path,
    env_files: &[String],
    command: &KernCommand,
    values: BTreeMap<String, String>,
    choice: &str,
    logical_key: String,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<FollowUp, EngineError> {
    let ran = run_heavy(shared, feature_id, cmd_rx, async {
        mark_running(shared, feature_id, step_id, cycle, repo_id, command).await?;
        execute_command(shared, worktree, env_files, command, values).await
    })
    .await?;
    let output = match ran {
        Ok(output) => output?,
        Err(Halt::Paused) => return Ok(FollowUp::HaltPaused),
        Err(Halt::Cancelled) => return Ok(FollowUp::HaltCancelled),
    };
    persist_command(
        shared,
        feature_id,
        step_id,
        cycle,
        repo_id,
        command,
        "executed",
        Some(choice),
        output.exit_code,
        Some(output.output.clone()),
        Some(logical_key),
    )
    .await?;
    Ok(FollowUp::Continue(handled_response(
        &command.request_id,
        "executed",
        output.exit_code,
        &output.output,
    )))
}

async fn ensure_permission_task(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    logical_key: &str,
    command: &str,
    instructions: &str,
    can_grant: bool,
) -> Result<String, EngineError> {
    if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, logical_key)
        .await?
        && existing.status == HumanTaskStatus::Pending
    {
        return Ok(existing.id);
    }
    if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, logical_key)
        .await?
        && existing.status == HumanTaskStatus::Resolved
    {
        return Ok(existing.id);
    }
    let option = |id: &str, label: &str, description: Option<&str>| HumanTaskOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: description.map(str::to_owned),
    };
    let mut options = vec![option(APPROVE_ONCE, "Permitir esta vez", None)];
    if can_grant {
        options.push(option(
            APPROVE_FEATURE,
            "Permitir para el resto de la feature",
            Some(
                "Vale para los comandos de implementación de este repositorio que usen estas variables. Si piden otras o podrían filtrar valores, vuelve a preguntar.",
            ),
        ));
    }
    options.push(option("deny", "Denegar", None));
    let created = shared
        .store
        .create_human_task_with_key(
            store::NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step_id.to_owned(),
                kind: HumanTaskKind::Permission,
                title: format!("Permitir comando: {command}"),
                instructions_md: instructions.to_owned(),
                options,
                expected_response: "Permití o denegá el comando.".to_owned(),
            },
            Some(logical_key),
            Some(&shared.redactor),
        )
        .await?;
    shared
        .events
        .publish(crate::events::FeatureNotification::TaskCreated(
            crate::feature_summary::task_record_to_protocol(created.task.clone()),
        ));
    shared
        .events
        .publish(crate::events::FeatureNotification::FeatureUpdated(
            crate::feature_summary::feature_to_summary(&created.feature),
        ));
    Ok(created.task.id)
}

struct Ran {
    exit_code: Option<i32>,
    output: String,
}

async fn execute_command(
    shared: &EngineShared,
    worktree: &Path,
    env_files: &[String],
    command: &KernCommand,
    mut allowed: BTreeMap<String, String>,
) -> Result<Ran, EngineError> {
    // These names affect the launcher before it applies the filesystem profile.
    allowed.retain(|name, _| {
        !matches!(
            name.as_str(),
            "HOME" | "PATH" | "TMPDIR" | "ENV" | "BASH_ENV"
        ) && !name.starts_with("DYLD_")
            && !name.starts_with("LD_")
    });
    let mut builder = RedactorBuilder::new();
    for value in allowed.values() {
        builder.add_secret(value);
    }
    let local = shared.redactor.merged_with(&builder.build());
    let scratch = tempfile::tempdir().map_err(|err| EngineError::InvalidState(err.to_string()))?;
    let protected = std::iter::once(shared.data_dir.clone())
        .chain(env_files.iter().map(std::path::PathBuf::from))
        .collect::<Vec<_>>();
    use agents::filesystem_sandbox::ShellResource;
    let resource = if let Some((port, local_only)) = database_network(&allowed) {
        ShellResource::Database { port, local_only }
    } else if command.purpose == "sandbox" && !command_exposes(&command.command) {
        ShellResource::LocalTest
    } else {
        ShellResource::Restricted
    };
    let tools = shared.data_dir.join(crate::setup_flow::TOOLS_DIR);
    let profile = agents::filesystem_sandbox::shell_profile(
        &[worktree, scratch.path()],
        &[&tools],
        &protected,
        resource,
    )
    .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    allowed.extend(
        agents::filesystem_sandbox::toolchain_env(scratch.path())
            .map_err(|err| EngineError::InvalidState(err.to_string()))?,
    );
    allowed.extend(crate::setup_flow::tools_env(&shared.data_dir));
    let mut host_env: BTreeMap<_, _> = std::env::vars().collect();
    for key in ["HOME", "TMPDIR"] {
        host_env.insert(
            key.to_owned(),
            scratch.path().to_string_lossy().into_owned(),
        );
    }
    let ran = run_shell(
        ShellRequest {
            command: &command.command,
            cwd: worktree,
            allowed_env: &allowed,
            host_env: &host_env,
            redactor: &local,
            timeout: COMMAND_TIMEOUT,
            sandbox_profile: Some(&profile),
        },
        &CancelToken::new(),
    )
    .await
    .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    let output = shared.redactor.redact(&ran.output);
    Ok(Ran {
        exit_code: ran.exit_code,
        output,
    })
}

fn database_network(values: &BTreeMap<String, String>) -> Option<(u16, bool)> {
    let parsed = values
        .get("DATABASE_URL")
        .and_then(|value| url::Url::parse(value).ok());
    let host = parsed.as_ref().and_then(url::Url::host_str).or_else(|| {
        ["DATABASE_HOST", "DB_HOST", "PGHOST"]
            .iter()
            .find_map(|key| values.get(*key).map(String::as_str))
    });
    let host = host?.trim_matches(['[', ']']);
    let local_only = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let port = parsed
        .as_ref()
        .and_then(url::Url::port)
        .or_else(|| {
            ["DATABASE_PORT", "DB_PORT", "PGPORT"]
                .iter()
                .find_map(|key| values.get(*key).and_then(|value| value.parse().ok()))
        })
        .unwrap_or(match parsed.as_ref().map(url::Url::scheme) {
            Some("mysql" | "mariadb") => 3306,
            Some("mongodb") => 27017,
            _ => 5432,
        });
    Some((port, local_only))
}

async fn mark_running(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    command: &KernCommand,
) -> Result<(), EngineError> {
    persist_command(
        shared, feature_id, step_id, cycle, repo_id, command, "running", None, None, None, None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn persist_command(
    shared: &EngineShared,
    feature_id: &str,
    step_id: &str,
    cycle: u32,
    repo_id: &str,
    command: &KernCommand,
    status: &str,
    decision: Option<&str>,
    exit_code: Option<i32>,
    output_text: Option<String>,
    logical_key: Option<String>,
) -> Result<(), EngineError> {
    let existing = shared
        .store
        .get_delegated_command(feature_id, &command.request_id)
        .await?;
    let id = existing
        .as_ref()
        .map_or_else(new_row_id, |row| row.id.clone());
    let created_at = existing
        .as_ref()
        .map_or_else(now_stamp, |row| row.created_at.clone());
    shared
        .store
        .upsert_delegated_command(&DelegatedCommandRecord {
            id,
            feature_id: feature_id.to_owned(),
            request_id: command.request_id.clone(),
            repo_id: repo_id.to_owned(),
            step_id: step_id.to_owned(),
            cycle,
            purpose: command.purpose.clone(),
            command: command.command.clone(),
            variable_names_json: serde_json::to_string(&command.variables)?,
            criteria_json: serde_json::to_string(&command.criteria)?,
            status: status.to_owned(),
            decision: decision.map(str::to_owned),
            exit_code,
            output_text: output_text.map(|text| shared.redactor.redact(&text)),
            logical_key,
            created_at,
            finished_at: (!matches!(status, "pending" | "running")).then(now_stamp),
        })
        .await?;
    Ok(())
}

fn handled_response(
    request_id: &str,
    status: &str,
    exit_code: Option<i32>,
    text: &str,
) -> AgentRequestResponse {
    AgentRequestResponse {
        request_id: request_id.to_owned(),
        decision: AgentRequestDecision::Deny,
        text: Some(text.to_owned()),
        payload: Some(json!({
            "kernHandled": true,
            "status": status,
            "exitCode": exit_code,
        })),
    }
}

/// Joins plain env-file names with the repository checkout.
///
/// The store keeps filenames, not paths. Values are read from the checkout,
/// never from the agent worktree and never from the process working directory.
pub fn resolve_env_files(repo_root: &Path, names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| repo_root.join(name).to_string_lossy().into_owned())
        .collect()
}

pub fn load_named_env(files: &[String], names: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if names.is_empty() {
        return out;
    }
    for path in files {
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        for (name, value) in parse_dotenv_values(&content) {
            if names.iter().any(|wanted| wanted == &name) {
                out.insert(name, value);
            }
        }
    }
    out
}

/// Anything that is not an explicit approval counts as a denial.
pub fn is_approval(option: Option<&str>) -> bool {
    option.is_some_and(|choice| choice.starts_with("approve"))
}

pub fn database_host(values: &BTreeMap<String, String>) -> String {
    for key in DATABASE_HOST_VARS {
        if let Some(value) = values.get(key) {
            return sanitize_host(value);
        }
    }
    "no configurado".to_owned()
}

pub fn sanitize_host(value: &str) -> String {
    let after_scheme = value.split("://").nth(1).unwrap_or(value);
    let after_user = after_scheme.split('@').next_back().unwrap_or(after_scheme);
    let host = after_user
        .split([':', '/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if host.is_empty() || host.contains(' ') {
        "no configurado".to_owned()
    } else {
        host.to_owned()
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn now_stamp() -> String {
    rfc3339_now()
}

fn rfc3339_now() -> String {
    let dt = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_question_goes_on_the_side_only_with_an_assumption() {
        let questions = parse_questions(&json!({"questions": [
            {"id": "q1", "question": "¿Qué texto lleva el botón?", "blocking": false, "assumption": "Guardar"},
            {"id": "q2", "question": "¿Borramos la tabla vieja?", "blocking": false},
            {"id": "q3", "question": "¿Usamos OAuth?", "why": "cambia el alcance"},
            "¿Y esto?"
        ]}));
        let waits: Vec<bool> = questions
            .iter()
            .map(DeveloperQuestion::waits_for_answer)
            .collect();
        assert_eq!(waits, [false, true, true, true]);
        assert_eq!(questions[0].assumption, "Guardar");
    }

    #[test]
    fn the_pull_request_lists_the_questions_left_on_the_side() {
        let task = |title: &str, instructions: &str| store::HumanTaskRecord {
            id: "t".to_owned(),
            feature_id: "f".to_owned(),
            step: "develop".to_owned(),
            logical_key: None,
            kind: HumanTaskKind::Question,
            title: title.to_owned(),
            instructions_md: instructions.to_owned(),
            options: Vec::new(),
            expected_response: String::new(),
            status: HumanTaskStatus::Pending,
            response: None,
            created_at: String::new(),
            resolved_at: None,
            blocking: false,
        };
        assert_eq!(with_side_questions("Body", &[]), "Body");
        let body = with_side_questions(
            "Body\n",
            &[task(
                "¿Qué texto lleva el botón?",
                &format!("Para el alta.\n\n{ASSUMPTION_MARK}Guardar"),
            )],
        );
        assert!(
            body.starts_with("Body\n\n## Preguntas sin responder"),
            "{body}"
        );
        assert!(
            body.ends_with("- ¿Qué texto lleva el botón? Supuesto: Guardar"),
            "{body}"
        );
    }

    #[test]
    fn classifies_by_purpose_and_never_implicitly_grants_an_environment() {
        let vars = ["DATABASE_URL".to_owned()];
        assert_eq!(
            classify_command("verify", "cargo test", &vars, true),
            CommandIntent::Manual
        );
        assert_eq!(
            classify_command("implement", "codegen", &vars, false),
            CommandIntent::AskPermission
        );
        assert_eq!(
            classify_command("implement", "touch marker", &[], false),
            CommandIntent::Reject
        );
        assert_eq!(
            classify_command("sandbox", "cargo test", &[], false),
            CommandIntent::Reject
        );
        assert_eq!(
            classify_command("sandbox", "cargo test", &[], true),
            CommandIntent::RunWithoutEnv
        );
        for command in [
            "/usr/bin/printenv",
            "(set)",
            "echo $VAR",
            "echo `command`",
            "true;/usr/bin/curl",
        ] {
            assert_eq!(
                classify_command("implement", command, &[], false),
                CommandIntent::AskPermission
            );
        }
    }

    #[test]
    fn legacy_permission_payload_is_not_a_delegated_command() {
        assert!(parse_kern_command("perm-1", &json!({"cmd": "codegen"})).is_none());
        let parsed = parse_kern_command(
            "event-id",
            &json!({
                "type": "kern.command",
                "requestId": "r1",
                "purpose": "implement",
                "command": "printf ok",
                "variables": ["DATABASE_URL"],
                "sandboxBlocked": false
            }),
        )
        .unwrap();
        assert_eq!(parsed.request_id, "r1");
        assert_eq!(parsed.command, "printf ok");
    }

    #[test]
    fn host_keeps_only_the_hostname() {
        assert_eq!(
            sanitize_host(
                "postgres://user:supersecretvalue-for-test@db.example.test:5432/app?ssl=1"
            ),
            "db.example.test"
        );
        assert!(!sanitize_host("postgres://user:secret@db.example.test/app").contains("secret"));
        assert!(output_is_sandbox_block(
            "openpty failed: Operation not permitted"
        ));
    }

    #[test]
    fn resolve_env_files_uses_the_checkout() {
        let root = Path::new("/repos/api");
        assert_eq!(
            resolve_env_files(root, &[".env".into()]),
            vec!["/repos/api/.env".to_owned()]
        );
    }
}
