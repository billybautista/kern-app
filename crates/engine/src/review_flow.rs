//! Structured review, finding repair, delivery checklist and the execution report.
//!
//! Escalation attempts and delivery revisions use an execution key that is not
//! the visible cycle, so they do not increment `feature_step_cycles`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use git::{
    DO_NOT_MERGE_END, DO_NOT_MERGE_START, GhCli, GitCli, PrRef, WorktreeManager, WorktreeSpec,
    diff_for_review, remove_delimited_block, render_do_not_merge_notice, upsert_delimited_block,
};
use kern_core::{
    HumanTaskKind, HumanTaskOption, HumanTaskStatus, format_rfc3339_ms, parse_rfc3339_ms,
};
use protocol::{
    FeatureFindingsResult, FeatureReport, FeatureStatus, FindingInfo, FindingObservationInfo,
    FindingResponseInfo, RepairAttemptInfo, ReportCriterion, ReportPullRequest,
};
use serde_json::{Value, json};
use store::review_state::{
    ChecklistItemRecord, DeliveryRevisionRecord, ExecutionCursorRecord, FindingObservationRecord,
    FindingRecord, FindingResponseRecord, PrReconciliationRecord, RepairAttemptRecord,
};
use store::{StepStatus, UpsertFeatureStep, WorktreeState};
use tokio::sync::mpsc;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::{CrashPoint, FeatureNotification};
use crate::feature_runner::{
    InternalStepOutcome, RunScope, RunnerCommand, TaskWaitOutcome, execute_agent_step,
    wait_for_task_resolution,
};
use crate::review_model::{
    DisputeEvent, ObservationMark, OpenBlocking, PromptFinding, ReportParts, ReportStepSpan,
    ReportTask, ReportUsageRow, ReviewPromptParts, assemble_report, build_review_prompt, cap_diff,
    dispute_pairs, extract_json_object, finding_identity, open_review_streak, parse_review_output,
    read_finding_responses, review_output_schema, should_escalate,
};
use crate::setter::{
    block_feature_with_keyed_technical_task, core_status_to_protocol, feature_to_summary,
    task_record_to_protocol,
};
use crate::step_planner::{
    PlannerDecision, delivery_failures, delivery_revision_of, newest_records, next_delivery_key,
    plan_after_failure, reuses_approval,
};
use crate::workflow_model::{AgentDef, FindingSeverity, Step, StepKind, Workflow, WorkflowRepos};

/// A finding the Reviewer may correct itself, as it was just recorded.
pub(crate) struct SmallFinding {
    pub file: String,
    pub observation: FindingObservationRecord,
}

#[derive(Debug, Clone)]
pub(crate) struct ManualItem {
    pub criterion_id: String,
    pub repo_id: Option<String>,
    pub steps_json: String,
    pub expected_result: String,
    pub reason: Option<String>,
}

const FIXES_NOTE: &str = "\n\n## Small fixes\nEach finding also needs `fix`: `small` or `large`. Use `small` only when you can correct it completely by editing nothing but the file of the finding, with a short and local change that needs no new design. Anything else is `large`. Do not edit anything in this turn: Kern asks for the small fixes afterwards.\n";

fn with_fixes_note(allow_fixes: bool, mut prompt: String) -> String {
    if allow_fixes {
        prompt.push_str(FIXES_NOTE);
    }
    prompt
}

fn now_rfc3339() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(0))
        .unwrap_or(0);
    format_rfc3339_ms(ms).unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_owned())
}

pub(crate) fn change_kind_from_steps(steps: &[store::FeatureStepRecord]) -> Option<String> {
    for step in steps.iter().rev() {
        let Some(raw) = step.output_json.as_deref() else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        if let Some(kind) = value
            .pointer("/evidence/plan/changeKind")
            .and_then(Value::as_str)
            .or_else(|| value.pointer("/plan/changeKind").and_then(Value::as_str))
        {
            return Some(kind.to_owned());
        }
    }
    None
}

/// Prompt of a turn that answers blocking findings, and the ids it must answer.
pub(crate) struct RepairTurn {
    pub prompt: String,
    pub finding_ids: Vec<String>,
}

/// Checks and tests whose last run failed. A finding stays open until a review
/// closes it, so a repair may be back here because of these and not the review.
fn current_gate_failures(
    workflow: &Workflow,
    steps: &[store::FeatureStepRecord],
) -> Vec<(String, Vec<String>)> {
    newest_records(steps)
        .into_iter()
        .filter(|record| record.status == StepStatus::Failed)
        .filter(|record| {
            workflow
                .steps
                .iter()
                .any(|step| step.id == record.step_id && matches!(step.kind, StepKind::Kern { .. }))
        })
        .map(|record| (record.step_id.clone(), step_findings(record)))
        .collect()
}

fn step_findings(record: &store::FeatureStepRecord) -> Vec<String> {
    record
        .findings_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .unwrap_or_default()
}

pub(crate) async fn repair_prompt_for_repo(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    steps: &[store::FeatureStepRecord],
    repo_id: &str,
    require_reproduction: bool,
    execution_key: &str,
) -> Result<Option<RepairTurn>, EngineError> {
    let open = open_blocking(shared, feature_id, Some(repo_id)).await?;
    let failures = if let Some(prefix) = execution_key.strip_suffix(":rescue") {
        let focused_key = format!("{prefix}:focused");
        steps
            .iter()
            .filter(|record| {
                record.execution_key == focused_key && record.status == StepStatus::Failed
            })
            .map(|record| (record.step_id.clone(), step_findings(record)))
            .collect()
    } else {
        current_gate_failures(workflow, steps)
    };
    if open.is_empty() && (failures.is_empty() || !execution_key.ends_with(":rescue")) {
        return Ok(None);
    }
    let attempts = shared.store.list_repair_attempts(feature_id).await?;
    let responses = shared.store.list_finding_responses(feature_id).await?;
    let mut notes = Vec::new();
    for attempt in attempts
        .iter()
        .filter(|attempt| attempt.repo_id == repo_id || attempt.repo_id.is_empty())
    {
        let summary = if attempt.summary.is_empty() {
            attempt.status.clone()
        } else {
            attempt.summary.clone()
        };
        notes.push((
            format!("attempt {} ({})", attempt.stage, attempt.agent_id),
            summary,
        ));
    }
    for finding in &open {
        for response in responses
            .iter()
            .filter(|response| response.finding_id == finding.id)
        {
            let mut detail = format!(
                "{} [cycle {} {}]: {}",
                finding.id, response.cycle, response.status, response.description
            );
            if let Some(test) = &response.reproduction_test {
                detail.push_str(&format!(" (repro: {test})"));
            }
            if let Some(res) = &response.reproduction_result {
                detail.push_str(&format!(" -> {res}"));
            }
            notes.push(("previous response".to_owned(), detail));
        }
        if let Some(reason) = &finding.reopen_reason {
            notes.push(("reopened".to_owned(), format!("{}: {reason}", finding.id)));
        }
    }
    Ok(Some(RepairTurn {
        prompt: render_repair_prompt(&open, &notes, &failures, require_reproduction),
        finding_ids: open.into_iter().map(|finding| finding.id).collect(),
    }))
}

/// A blocking finding the Developer repairs as its own task.
pub(crate) struct FindingTask {
    pub finding_id: String,
    pub title: String,
    pub delicate: bool,
    /// Everything about this finding and nothing about the others.
    pub prompt: String,
}

/// The tasks of a repository when a review that fixes small things sent the work
/// back to `step`. `None` keeps the single repair turn: a failed check, an
/// escalation attempt or a review without `fixes`.
pub(crate) async fn finding_tasks_for_repo(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    steps: &[store::FeatureStepRecord],
    repo_id: &str,
    execution_key: &str,
) -> Result<Option<Vec<FindingTask>>, EngineError> {
    if execution_key.starts_with("attempt:") {
        return Ok(None);
    }
    let sent_back_by = newest_records(steps)
        .into_iter()
        .rev()
        .find(|record| record.status == StepStatus::Failed)
        .and_then(|record| workflow.steps.iter().find(|item| item.id == record.step_id));
    let from_fixing_review = sent_back_by.is_some_and(|review| {
        review.fixes.is_some()
            && workflow
                .failure_rule(review)
                .is_some_and(|rule| rule.go_to == step.id)
    });
    if !from_fixing_review {
        return Ok(None);
    }
    let open = open_blocking(shared, feature_id, Some(repo_id)).await?;
    let responses = shared.store.list_finding_responses(feature_id).await?;
    let tasks: Vec<FindingTask> = open
        .into_iter()
        .map(|finding| {
            let mut notes: Vec<(String, String)> = responses
                .iter()
                .filter(|response| response.finding_id == finding.id)
                .map(|response| {
                    (
                        "response".to_owned(),
                        format!("{}: {}", response.status, response.description),
                    )
                })
                .collect();
            if let Some(reason) = &finding.reopen_reason {
                notes.push(("reopened".to_owned(), reason.clone()));
            }
            FindingTask {
                finding_id: finding.id.clone(),
                title: finding.title.clone(),
                delicate: finding.severity == FindingSeverity::Critical.as_str(),
                prompt: render_repair_prompt(std::slice::from_ref(&finding), &notes, &[], false),
            }
        })
        .collect();
    Ok((!tasks.is_empty()).then_some(tasks))
}

pub(crate) async fn delivery_revision_prompt_for_repo(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
) -> Result<Option<String>, EngineError> {
    if revision == 0 {
        return Ok(None);
    }
    let Some(current) = shared.store.current_delivery_revision(feature_id).await? else {
        return Ok(None);
    };
    if current.revision != revision {
        return Ok(None);
    }
    let reason = current
        .reason
        .unwrap_or_else(|| "Se pidió una revisión de la entrega.".to_owned());
    Ok(Some(format!(
        "# Delivery revision {revision}\n\nAddress the requested change or rejected criterion below:\n- {reason}\n"
    )))
}

fn render_repair_prompt(
    open: &[OpenFinding],
    attempts: &[(String, String)],
    gate_failures: &[(String, Vec<String>)],
    require_reproduction: bool,
) -> String {
    let mut out = String::from("# Repair blocking findings\n\n");
    if require_reproduction {
        out.push_str(
            "This is a focused attempt. First add a test that reproduces each finding, run it, then fix the cause.\n\n",
        );
    }
    for (stage, summary) in attempts {
        out.push_str(&format!("- previous {stage}: {summary}\n"));
    }
    out.push_str("\nOpen findings:\n");
    for finding in open {
        out.push_str(&format!(
            "- id={} severity={} file={}:{} title={}\n  detail={}\n  recommendation={}\n",
            finding.id,
            finding.severity,
            finding.file,
            finding.line,
            finding.title,
            finding.detail,
            finding.recommendation
        ));
    }
    if !gate_failures.is_empty() {
        out.push_str("\nFailed steps from verification (address these before they run again):\n");
        for (step_id, findings) in gate_failures {
            if findings.is_empty() {
                out.push_str(&format!("- {step_id}: failed\n"));
            }
            for finding in findings {
                out.push_str(&format!("- {step_id}: {finding}\n"));
            }
        }
    }
    out.push_str(
        "\nReturn JSON {\"findingResponses\":[{\"findingId\",\"status\":\"fixed\"|\"disputed\",\"description\",\"reproductionTest\",\"reproductionResult\"}]} with exactly one entry per finding id above.",
    );
    out.push_str(if require_reproduction {
        " Both reproduction fields are required.\n"
    } else {
        " Use null for the reproduction fields when there is none.\n"
    });
    out
}

#[derive(Debug, Clone)]
struct OpenFinding {
    id: String,
    repo_id: String,
    severity: String,
    file: String,
    line: u32,
    title: String,
    detail: String,
    recommendation: String,
    open_reviews: u32,
    dispute_pairs: u32,
    human_resolution: Option<String>,
    reopen_reason: Option<String>,
}

async fn open_blocking(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: Option<&str>,
) -> Result<Vec<OpenFinding>, EngineError> {
    open_blocking_excluding(shared, feature_id, repo_id, None).await
}

async fn open_blocking_excluding(
    shared: &EngineShared,
    feature_id: &str,
    repo_id: Option<&str>,
    exclude_run: Option<(&str, u32, &str)>,
) -> Result<Vec<OpenFinding>, EngineError> {
    let findings = shared.store.list_findings(feature_id).await?;
    let observations = shared.store.list_observations(feature_id).await?;
    let responses = shared.store.list_finding_responses(feature_id).await?;
    let mut out = Vec::new();
    for finding in findings {
        if repo_id.is_some_and(|repo| repo != finding.repo_id) {
            continue;
        }
        if finding.human_resolution.as_deref() == Some("accepted") {
            continue;
        }
        let mut marks = Vec::new();
        let mut latest: Option<&FindingObservationRecord> = None;
        let mut events = Vec::new();
        let mut reopen_reason = None;
        for response in responses
            .iter()
            .filter(|response| response.finding_id == finding.finding_id)
        {
            events.push((
                response.cycle,
                response.created_at.clone(),
                0u8,
                if response.status == "disputed" {
                    DisputeEvent::Disputed
                } else {
                    DisputeEvent::Fixed
                },
            ));
        }
        for observation in observations
            .iter()
            .filter(|observation| observation.finding_id == finding.finding_id)
        {
            if let Some((ex_step, ex_cycle, ex_key)) = exclude_run
                && observation.step_id == ex_step
                && observation.cycle == ex_cycle
                && observation.execution_key == ex_key
            {
                continue;
            }
            latest = Some(observation);
            if observation.decision.as_deref() == Some("reopened") {
                reopen_reason = observation.decision_reason.clone();
            }
            marks.push(if observation.status == "closed" {
                ObservationMark::Closed
            } else {
                ObservationMark::Open
            });
            events.push((
                observation.cycle,
                observation.created_at.clone(),
                1u8,
                if observation.status == "closed" {
                    DisputeEvent::Closed
                } else if observation.decision.as_deref() == Some("reopened") {
                    DisputeEvent::Reopened
                } else {
                    continue;
                },
            ));
        }
        let Some(latest) = latest else {
            continue;
        };
        if latest.status == "closed" || !latest.blocking {
            continue;
        }
        events.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then(left.1.cmp(&right.1))
                .then(left.2.cmp(&right.2))
        });
        let pairs = dispute_pairs(
            &events
                .into_iter()
                .map(|(_, _, _, event)| event)
                .collect::<Vec<_>>(),
        );
        out.push(OpenFinding {
            id: finding.finding_id,
            repo_id: finding.repo_id,
            severity: latest.severity.clone(),
            file: finding.file_path.clone(),
            line: latest.line,
            title: latest.title.clone(),
            detail: latest.detail.clone(),
            recommendation: latest.recommendation.clone(),
            open_reviews: open_review_streak(&marks),
            dispute_pairs: pairs,
            human_resolution: finding.human_resolution,
            reopen_reason,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finish_agent_output(
    shared: &EngineShared,
    feature_id: &str,
    _step_id: &str,
    cycle: u32,
    execution_key: &str,
    skip_repair: bool,
    require_reproduction: bool,
    output: Value,
) -> Result<InternalStepOutcome, EngineError> {
    if skip_repair {
        return Ok(InternalStepOutcome::Passed {
            output: Some(output),
        });
    }
    let Some(repos) = output.get("repos").and_then(Value::as_array) else {
        return Ok(InternalStepOutcome::Passed {
            output: Some(output),
        });
    };
    for repo_out in repos {
        let repo_id = repo_out.get("repoId").and_then(Value::as_str).unwrap_or("");
        let open = open_blocking(shared, feature_id, Some(repo_id)).await?;
        if open.is_empty() {
            continue;
        }
        let text = repo_out
            .get("finalText")
            .and_then(Value::as_str)
            .unwrap_or("");
        let structured = repo_out.get("structuredOutput").cloned();
        let ids: Vec<String> = open.iter().map(|finding| finding.id.clone()).collect();
        let responses =
            match read_finding_responses(structured.as_ref(), text, &ids, require_reproduction) {
                Ok(responses) => responses,
                Err(message) => {
                    return Ok(InternalStepOutcome::Failed {
                        findings: vec![message],
                    });
                }
            };
        for response in responses {
            shared
                .store
                .upsert_finding_response(&FindingResponseRecord {
                    id: String::new(),
                    feature_id: feature_id.to_owned(),
                    finding_id: response.finding_id,
                    cycle,
                    execution_key: execution_key.to_owned(),
                    status: if response.fixed {
                        "fixed".to_owned()
                    } else {
                        "disputed".to_owned()
                    },
                    description: shared.redactor.redact(&response.description),
                    reproduction_test: response
                        .reproduction_test
                        .map(|value| shared.redactor.redact(&value)),
                    reproduction_result: response
                        .reproduction_result
                        .map(|value| shared.redactor.redact(&value)),
                    created_at: now_rfc3339(),
                })
                .await?;
        }
    }
    Ok(InternalStepOutcome::Passed {
        output: Some(output),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_review_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    step_index: i64,
    agent_id: &str,
    cycle: u32,
    scope: &RunScope,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let Some(agent) = workflow.find_agent(agent_id) else {
        return Ok(InternalStepOutcome::Blocked {
            reason: format!("Agente '{agent_id}' no encontrado."),
        });
    };
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    let steps = shared.store.list_feature_steps(feature_id).await?;
    let brief_json = shared
        .store
        .get_feature_brief(feature_id, None)
        .await?
        .map(|brief| brief.brief_json)
        .unwrap_or_else(|| "{}".to_owned());
    let failure_cycles = shared.store.get_step_cycles(feature_id).await?;
    let review_index = usize::try_from(step_index)
        .ok()
        .filter(|index| *index < workflow.steps.len())
        .ok_or_else(|| EngineError::InvalidState("review sin índice".to_owned()))?;
    let review_run = crate::review_evidence::ReviewRun {
        workflow,
        steps: &steps,
        failure_cycles: &failure_cycles,
        review_index,
        cycle,
        execution_key: &scope.execution_key,
        single_repo: worktrees.len() == 1,
    };
    let git = GitCli::new(shared.git_config.clone());
    // An escalation attempt only judges what the stronger repair did.
    let allow_fixes = step.fixes.is_some() && !scope.execution_key.starts_with("attempt:");
    let mut prompts = BTreeMap::new();
    let target_names = match &workflow.repos {
        WorkflowRepos::Explicit(names) => names.clone(),
        WorkflowRepos::Setter => serde_json::from_str::<protocol::Brief>(&brief_json)?
            .affected_repos
            .into_iter()
            .map(|repo| repo.repo)
            .collect(),
    };
    for repo in ws.repositories.iter().filter(|repo| {
        (target_names.is_empty() || target_names.contains(&repo.name))
            && agent
                .repos
                .as_ref()
                .is_none_or(|allowed| allowed.contains(&repo.name))
    }) {
        let Some(wt) = worktrees
            .iter()
            .find(|wt| wt.repo_id == repo.id && wt.state == WorktreeState::Active)
        else {
            return Ok(InternalStepOutcome::Failed {
                findings: vec![format!(
                    "El review requiere un worktree activo para '{}'.",
                    repo.name
                )],
            });
        };
        let open = open_blocking_excluding(
            shared,
            feature_id,
            Some(&repo.id),
            Some((&step.id, cycle, &scope.execution_key)),
        )
        .await?;
        let diff =
            match diff_for_review(&git, PathBuf::from(&wt.path).as_path(), &wt.base_sha).await {
                Ok(diff) => cap_diff(&shared.redactor.redact(&diff)),
                Err(err) => {
                    return Ok(InternalStepOutcome::Failed {
                        findings: vec![format!(
                            "Diff no disponible para '{}': {}",
                            repo.name,
                            shared.redactor.redact(&err.to_string())
                        )],
                    });
                }
            };
        let prompt_findings: Vec<PromptFinding> = open
            .iter()
            .map(|finding| PromptFinding {
                id: finding.id.clone(),
                severity: finding.severity.clone(),
                file: finding.file.clone(),
                line: finding.line,
            })
            .collect();
        let evidence = review_run.evidence_for(repo);
        prompts.insert(
            repo.id.clone(),
            with_fixes_note(
                allow_fixes,
                build_review_prompt(&ReviewPromptParts {
                    brief_json: &brief_json,
                    plan_json: evidence.plan.as_deref(),
                    diff: &diff,
                    checks_json: evidence.checks.as_deref(),
                    tests_json: evidence.tests.as_deref(),
                    qa_report: evidence.qa.as_deref(),
                    open_findings: &prompt_findings,
                }),
            ),
        );
    }
    if prompts.is_empty() {
        return Ok(InternalStepOutcome::Failed {
            findings: vec![format!(
                "No hay repositorios asignados para el Reviewer '{agent_id}'."
            )],
        });
    }
    let review_scope = RunScope {
        execution_key: scope.execution_key.clone(),
        force_read_only: true,
        fresh_session: true,
        prompts_by_repo: prompts,
        output_schema: Some(review_output_schema(allow_fixes)),
        agent_override: scope.agent_override.clone(),
        require_reproduction: false,
        validate_responses: false,
        delivery_revision: scope.delivery_revision,
    };
    let outcome = execute_agent_step(
        shared,
        feature_id,
        workflow,
        step,
        step_index,
        agent_id,
        cycle,
        &review_scope,
        cmd_rx,
    )
    .await?;
    let InternalStepOutcome::Passed { output } = outcome else {
        return Ok(outcome);
    };
    let Some(output) = output else {
        return Ok(InternalStepOutcome::Failed {
            findings: vec!["la salida del review está vacía".to_owned()],
        });
    };
    interpret_review(
        shared,
        feature_id,
        workflow,
        step,
        allow_fixes.then_some(agent),
        &review_scope.prompts_by_repo,
        cycle,
        &scope.execution_key,
        &output,
        cmd_rx,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn interpret_review(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    fixer: Option<&AgentDef>,
    prompts: &BTreeMap<String, String>,
    cycle: u32,
    execution_key: &str,
    output: &Value,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let repos = output
        .get("repos")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if repos.is_empty() {
        return Ok(InternalStepOutcome::Failed {
            findings: vec!["la salida del review no incluye repositorios revisados".to_owned()],
        });
    }
    let blocking = step.effective_blocking_severities();
    let mut validated = BTreeMap::new();
    for repo_out in &repos {
        let repo_id = repo_out
            .get("repoId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !prompts.contains_key(&repo_id) || validated.contains_key(&repo_id) {
            return Ok(InternalStepOutcome::Failed {
                findings: vec![
                    "La salida del review incluye un repositorio duplicado o sin diff.".to_owned(),
                ],
            });
        }
        let prior_open = open_blocking_excluding(
            shared,
            feature_id,
            Some(&repo_id),
            Some((&step.id, cycle, execution_key)),
        )
        .await?;
        let expected: Vec<String> = prior_open
            .iter()
            .map(|finding| finding.id.clone())
            .collect();
        let text = repo_out
            .get("finalText")
            .and_then(Value::as_str)
            .unwrap_or("");
        let structured = repo_out.get("structuredOutput").cloned();
        let parsed = match extract_json_object(structured.as_ref(), text, "findings")
            .and_then(|value| parse_review_output(&value, &expected))
        {
            Ok(parsed) => parsed,
            Err(message) => {
                return Ok(InternalStepOutcome::Failed {
                    findings: vec![message],
                });
            }
        };
        let mut finding_ids = BTreeSet::new();
        for finding in &parsed.findings {
            let id = finding_identity(&repo_id, &finding.file, &finding.category, &finding.title);
            if !finding_ids.insert(id.clone()) {
                return Ok(InternalStepOutcome::Failed {
                    findings: vec![format!(
                        "Review inválido: findings repite el hallazgo {id}."
                    )],
                });
            }
            if parsed
                .decisions
                .iter()
                .any(|decision| decision.finding_id == id && decision.closed)
            {
                return Ok(InternalStepOutcome::Failed {
                    findings: vec![format!(
                        "Review contradictorio: el hallazgo {id} figura abierto en findings y cerrado en previousDecisions."
                    )],
                });
            }
        }
        validated.insert(repo_id, (parsed, prior_open));
    }
    if validated.len() != prompts.len() {
        return Ok(InternalStepOutcome::Failed {
            findings: vec![
                "La salida del review no cubre todos los repositorios con diff.".to_owned(),
            ],
        });
    }
    let mut fixable: Vec<(String, Vec<SmallFinding>)> = Vec::new();
    for (repo_id, (parsed, prior_open)) in validated {
        let mut small = Vec::new();
        for finding in &parsed.findings {
            let id = finding_identity(&repo_id, &finding.file, &finding.category, &finding.title);
            let is_blocking = blocking.contains(&finding.severity);
            shared
                .store
                .upsert_finding(&FindingRecord {
                    feature_id: feature_id.to_owned(),
                    finding_id: id.clone(),
                    repo_id: repo_id.clone(),
                    file_path: finding.file.clone(),
                    category: finding.category.clone(),
                    title_normalized: crate::review_model::normalize_token(&finding.title),
                    human_resolution: None,
                })
                .await?;
            let decision = parsed
                .decisions
                .iter()
                .find(|decision| decision.finding_id == id);
            let observation = FindingObservationRecord {
                id: String::new(),
                feature_id: feature_id.to_owned(),
                finding_id: id,
                repo_id: repo_id.clone(),
                step_id: step.id.clone(),
                cycle,
                execution_key: execution_key.to_owned(),
                severity: finding.severity.as_str().to_owned(),
                line: finding.line,
                title: shared.redactor.redact(&finding.title),
                detail: shared.redactor.redact(&finding.detail),
                recommendation: shared.redactor.redact(&finding.recommendation),
                blocking: is_blocking,
                status: "open".to_owned(),
                decision: decision.map(|_| "reopened".to_owned()),
                decision_reason: decision.map(|item| shared.redactor.redact(&item.reason)),
                created_at: now_rfc3339(),
            };
            shared.store.upsert_observation(&observation).await?;
            // A manifest changes what gets installed, so it is never a small fix.
            let manifest = std::path::Path::new(&finding.file)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(git::is_manifest_file);
            if finding.small && !manifest {
                small.push(SmallFinding {
                    file: finding.file.trim_start_matches("./").to_owned(),
                    observation,
                });
            }
        }
        if !small.is_empty() {
            fixable.push((repo_id.clone(), small));
        }
        for decision in &parsed.decisions {
            if parsed.findings.iter().any(|finding| {
                finding_identity(&repo_id, &finding.file, &finding.category, &finding.title)
                    == decision.finding_id
            }) {
                continue;
            }
            let findings = shared.store.list_findings(feature_id).await?;
            let Some(row) = findings
                .iter()
                .find(|row| row.finding_id == decision.finding_id)
            else {
                continue;
            };
            let prev = prior_open
                .iter()
                .find(|item| item.id == decision.finding_id);
            let severity = prev
                .map(|item| item.severity.clone())
                .unwrap_or_else(|| FindingSeverity::High.as_str().to_owned());
            let line = prev.map(|item| item.line).unwrap_or(1);
            let title = prev
                .map(|item| item.title.clone())
                .unwrap_or_else(|| row.title_normalized.clone());
            let detail = prev
                .map(|item| item.detail.clone())
                .unwrap_or_else(|| shared.redactor.redact(&decision.reason));
            let recommendation = prev
                .map(|item| item.recommendation.clone())
                .unwrap_or_default();
            shared
                .store
                .upsert_observation(&FindingObservationRecord {
                    id: String::new(),
                    feature_id: feature_id.to_owned(),
                    finding_id: decision.finding_id.clone(),
                    repo_id: row.repo_id.clone(),
                    step_id: step.id.clone(),
                    cycle,
                    execution_key: execution_key.to_owned(),
                    severity,
                    line,
                    title,
                    detail,
                    recommendation,
                    blocking: true,
                    status: if decision.closed { "closed" } else { "open" }.to_owned(),
                    decision: Some(
                        if decision.closed {
                            "closed"
                        } else {
                            "reopened"
                        }
                        .to_owned(),
                    ),
                    decision_reason: Some(shared.redactor.redact(&decision.reason)),
                    created_at: now_rfc3339(),
                })
                .await?;
        }
    }
    if let Some(agent) = fixer {
        for (repo_id, small) in fixable {
            let run = crate::review_fix::FixRun {
                step,
                agent,
                cycle,
                execution_key,
                repo_id: &repo_id,
            };
            let fixed = match crate::review_fix::fix_small_findings(
                shared, feature_id, &run, &small, cmd_rx,
            )
            .await?
            {
                Ok(fixed) => fixed,
                Err(halt) => return Ok(halt),
            };
            for finding in small
                .into_iter()
                .filter(|finding| fixed.contains(&finding.observation.finding_id))
            {
                let mut closed = finding.observation;
                closed.status = "closed".to_owned();
                closed.decision = Some("closed".to_owned());
                closed.decision_reason = Some("Corregido por el Reviewer en la review.".to_owned());
                closed.created_at = now_rfc3339();
                shared.store.upsert_observation(&closed).await?;
            }
        }
    }
    let open = open_blocking(shared, feature_id, None).await?;
    let clean = open.is_empty();
    for repo_out in &repos {
        let Some(repo_id) = repo_out.get("repoId").and_then(Value::as_str) else {
            continue;
        };
        let repo_clean = !open.iter().any(|finding| finding.repo_id == repo_id);
        let _ = shared
            .store
            .set_gate_indicator(
                feature_id,
                repo_id,
                cycle,
                execution_key,
                "review",
                repo_clean,
            )
            .await;
    }
    if clean {
        // A delivery revision continues past review. A repair cursor ends here and
        // `finish_execution_cursor` records the closed review without adding a cycle.
        return Ok(InternalStepOutcome::Passed {
            output: Some(output.clone()),
        });
    }
    if let Some(outcome) = resolve_disputes(shared, feature_id, step, &open, cmd_rx).await? {
        return Ok(outcome);
    }
    let open = open_blocking(shared, feature_id, None).await?;
    if open.is_empty() {
        return Ok(InternalStepOutcome::Passed {
            output: Some(output.clone()),
        });
    }
    // Escalation attempts already have their own cursor. Finishing this review
    // lets that cursor advance to rescue or to the technical block. Starting
    // another focused attempt here would nest a second cycle.
    if execution_key.starts_with("attempt:") {
        return Ok(InternalStepOutcome::Passed {
            output: Some(output.clone()),
        });
    }
    let rule = workflow.failure_rule(step);
    // A delivery revision counts its own failures, so it starts with the full limit.
    let used_by_step = match delivery_revision_of(execution_key) {
        Some(revision) => delivery_failures(
            &shared.store.list_feature_steps(feature_id).await?,
            revision,
        ),
        None => shared.store.get_step_cycles(feature_id).await?,
    };
    let used = used_by_step.get(&step.id).copied().unwrap_or(0);
    let max_cycles = rule.as_ref().map(|rule| rule.max_cycles).unwrap_or(2);
    let escalate = should_escalate(
        &open
            .iter()
            .map(|finding| OpenBlocking {
                open_reviews: finding.open_reviews,
            })
            .collect::<Vec<_>>(),
        used,
        max_cycles,
    );
    if !escalate {
        return Ok(InternalStepOutcome::Failed {
            findings: open
                .iter()
                .map(|finding| {
                    format!(
                        "{}|review|{}: {}",
                        finding.repo_id, finding.severity, finding.title
                    )
                })
                .collect(),
        });
    }
    start_focused_attempt(
        shared,
        feature_id,
        workflow,
        step,
        cycle,
        execution_key,
        &open,
    )
    .await?;
    Ok(InternalStepOutcome::Rewind)
}

async fn resolve_disputes(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    open: &[OpenFinding],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<Option<InternalStepOutcome>, EngineError> {
    for finding in open {
        if finding.dispute_pairs < 2 || finding.human_resolution.is_some() {
            continue;
        }
        let key = format!("dispute:{}", finding.id);
        let task_id = ensure_question_task(
            shared,
            feature_id,
            &step.id,
            &key,
            "Discrepancia de review",
            &format!(
                "El hallazgo {} fue discutido dos veces. ¿Aceptás la discrepancia o exigís la corrección?",
                finding.id
            ),
            &[
                ("accept", "Aceptar la discrepancia"),
                ("fix", "Exigir la corrección"),
            ],
        )
        .await?;
        let TaskWaitOutcome::Resolved(task) =
            wait_for_task_resolution(shared, &task_id, cmd_rx).await?
        else {
            return Ok(Some(InternalStepOutcome::Paused));
        };
        let option = task
            .response
            .as_ref()
            .and_then(|response| response.selected_option.clone())
            .unwrap_or_default();
        if option == "accept" {
            shared
                .store
                .set_finding_resolution(feature_id, &finding.id, "accepted")
                .await?;
        } else {
            shared
                .store
                .set_finding_resolution(feature_id, &finding.id, "fix_required")
                .await?;
        }
    }
    Ok(None)
}

/// `origin` is the run whose review escalated. A delivery revision reuses the
/// visible cycle, so its run is part of the key to keep attempts apart.
fn focused_attempt_key(step_id: &str, cycle: u32, origin: &str) -> String {
    if origin.is_empty() {
        format!("attempt:{step_id}:{cycle}:focused")
    } else {
        format!("attempt:{step_id}:{cycle}:{origin}:focused")
    }
}

async fn start_focused_attempt(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    cycle: u32,
    origin: &str,
    open: &[OpenFinding],
) -> Result<(), EngineError> {
    let Some(agent) = workflow.original_repair_agent(step) else {
        return Err(EngineError::InvalidState(
            "el review no tiene un developer de reparación".to_owned(),
        ));
    };
    let Some(go_to) = workflow.failure_rule(step).map(|rule| rule.go_to) else {
        return Err(EngineError::InvalidState(
            "el review no tiene destino de reparación".to_owned(),
        ));
    };
    let Some(resume) = workflow.step_index(&go_to) else {
        return Err(EngineError::InvalidState(format!(
            "el paso {go_to} no existe"
        )));
    };
    let Some(end) = workflow.step_index(&step.id) else {
        return Err(EngineError::InvalidState("review sin índice".to_owned()));
    };
    let key = focused_attempt_key(&step.id, cycle, origin);
    let summary = open
        .iter()
        .map(|finding| format!("{} {}", finding.id, finding.title))
        .collect::<Vec<_>>()
        .join("; ");
    shared
        .store
        .upsert_repair_attempt(&RepairAttemptRecord {
            id: String::new(),
            feature_id: feature_id.to_owned(),
            repo_id: open
                .first()
                .map(|finding| finding.repo_id.clone())
                .unwrap_or_default(),
            step_id: step.id.clone(),
            cycle,
            execution_key: key.clone(),
            stage: "focused".to_owned(),
            agent_id: agent.id.clone(),
            provider: agent.provider.clone(),
            model: agent.model.clone(),
            status: "running".to_owned(),
            findings_json: serde_json::to_string(
                &open
                    .iter()
                    .map(|finding| finding.id.clone())
                    .collect::<Vec<_>>(),
            )?,
            summary: shared.redactor.redact(&summary),
            started_at: Some(now_rfc3339()),
            finished_at: None,
        })
        .await?;
    put_cursor(
        shared,
        feature_id,
        &key,
        delivery_revision_of(origin).unwrap_or(0),
        resume,
        end,
        cycle,
        "repair_focused",
        &agent.id,
    )
    .await?;
    crate::feature_runner::emit_feature_event(
        shared,
        feature_id,
        protocol::FeatureEventKind::Escalation,
        json!({
            "repoId": open.first().map(|finding| finding.repo_id.as_str()).unwrap_or(""),
            "stepId": step.id,
            "cycle": cycle,
            "execution": key,
            "stage": "focused",
            "agent": agent.id,
            "findings": open.iter().map(|finding| &finding.id).collect::<Vec<_>>(),
            "result": "started"
        }),
    )
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn put_cursor(
    shared: &EngineShared,
    feature_id: &str,
    execution_key: &str,
    revision: u32,
    resume: usize,
    end: usize,
    cycle: u32,
    kind: &str,
    agent_id: &str,
) -> Result<(), EngineError> {
    shared
        .store
        .put_execution_cursor(&ExecutionCursorRecord {
            feature_id: feature_id.to_owned(),
            execution_key: execution_key.to_owned(),
            revision,
            resume_step_index: i64::try_from(resume).unwrap_or(0),
            end_step_index: i64::try_from(end).unwrap_or(0),
            visible_cycle: cycle,
            kind: kind.to_owned(),
            agent_id: agent_id.to_owned(),
            status: "active".to_owned(),
        })
        .await?;
    Ok(())
}

pub(crate) async fn finish_execution_cursor(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    cursor: &ExecutionCursorRecord,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<(), EngineError> {
    let failed_steps = failed_steps_in_cursor(shared, feature_id, workflow, cursor).await?;
    if cursor.kind == "delivery_revision" {
        if !failed_steps.is_empty() {
            let summary = format_failed_cursor_steps(&failed_steps);
            block_feature_with_keyed_technical_task(
                shared,
                feature_id,
                "delivery",
                &format!("technical:delivery:{}", cursor.revision),
                &format!("La revisión de entrega falló verificación:\n{summary}"),
            )
            .await?;
            // The cursor stays: resuming runs the revision again under a new key.
            return Ok(());
        }
        let resume = usize::try_from(cursor.resume_step_index).unwrap_or(0);
        let end = usize::try_from(cursor.end_step_index).unwrap_or(0);
        for (idx, step) in workflow
            .steps
            .iter()
            .enumerate()
            .take(end.saturating_add(1))
            .skip(resume)
        {
            if let Some(record) = shared
                .store
                .get_feature_step_scoped(
                    feature_id,
                    &step.id,
                    cursor.visible_cycle,
                    &cursor.execution_key,
                )
                .await?
            {
                shared
                    .store
                    .upsert_feature_step(UpsertFeatureStep {
                        feature_id: feature_id.to_owned(),
                        step_index: i64::try_from(idx).unwrap_or(record.step_index),
                        step_id: step.id.clone(),
                        cycle: cursor.visible_cycle,
                        execution_key: String::new(),
                        status: StepStatus::Done,
                        output_json: record.output_json,
                        findings_json: record.findings_json,
                    })
                    .await?;
            }
        }
        shared.store.clear_execution_cursor(feature_id).await?;
        return Ok(());
    }
    let open = open_blocking(shared, feature_id, None).await?;
    let end_idx = usize::try_from(cursor.end_step_index).unwrap_or(0);
    let review = workflow
        .steps
        .get(end_idx)
        .filter(|step| workflow.is_review_step(step))
        .or_else(|| {
            workflow
                .steps
                .iter()
                .find(|step| workflow.is_review_step(step))
        });
    let stage = if cursor.execution_key.ends_with(":rescue") {
        "rescue"
    } else {
        "focused"
    };
    if open.is_empty() && failed_steps.is_empty() {
        mark_attempt_status(shared, feature_id, &cursor.execution_key, "done", "").await?;
        let step_id = review.map(|step| step.id.as_str()).unwrap_or("review");
        crate::feature_runner::emit_feature_event(
            shared,
            feature_id,
            protocol::FeatureEventKind::Escalation,
            json!({
                "repoId": "",
                "stepId": step_id,
                "cycle": cursor.visible_cycle,
                "execution": cursor.execution_key,
                "stage": stage,
                "agent": cursor.agent_id,
                "findings": [],
                "result": "resolved"
            }),
        )
        .await?;
        if cursor.revision > 0 {
            // The attempt closed the findings of a delivery revision: keep delivering
            // from the step after the review.
            let steps = shared.store.list_feature_steps(feature_id).await?;
            put_cursor(
                shared,
                feature_id,
                &next_delivery_key(&steps, cursor.revision),
                cursor.revision,
                end_idx.saturating_add(1),
                workflow.steps.len().saturating_sub(1),
                cursor.visible_cycle,
                "delivery_revision",
                &cursor.agent_id,
            )
            .await?;
            return Ok(());
        }
        if let Some(step) = review {
            mark_visible_step(
                shared,
                feature_id,
                workflow,
                step,
                cursor.visible_cycle,
                StepStatus::Done,
            )
            .await?;
        }
        shared.store.clear_execution_cursor(feature_id).await?;
        return Ok(());
    }
    let failure_summary = format_failed_cursor_steps(&failed_steps);
    mark_attempt_status(
        shared,
        feature_id,
        &cursor.execution_key,
        "failed",
        &failure_summary,
    )
    .await?;
    let step_id = review.map(|step| step.id.as_str()).unwrap_or("review");
    let will_escalate_to_rescue = stage == "focused" && review.is_some();
    crate::feature_runner::emit_feature_event(
        shared,
        feature_id,
        protocol::FeatureEventKind::Escalation,
        json!({
            "repoId": open.first().map(|finding| finding.repo_id.as_str()).unwrap_or(""),
            "stepId": step_id,
            "cycle": cursor.visible_cycle,
            "execution": cursor.execution_key,
            "stage": stage,
            "agent": cursor.agent_id,
            "findings": open.iter().map(|finding| &finding.id).collect::<Vec<_>>(),
            "failedSteps": failed_steps.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            "result": if will_escalate_to_rescue { "unresolved" } else { "blocked" }
        }),
    )
    .await?;
    if let Some(step) = review.filter(|_| will_escalate_to_rescue) {
        let repo_names = rescue_repos(
            shared,
            feature_id,
            workflow,
            step,
            &open,
            !failed_steps.is_empty(),
        )
        .await?;
        let selected_rescue = select_available_rescue_agent(shared, workflow, step, &repo_names);
        match selected_rescue {
            Some(agent) => {
                start_rescue_attempt(shared, feature_id, step, cursor, agent, &open).await?;
            }
            None => {
                let mut key = format!("rescue-assign:{}:{}", step.id, cursor.visible_cycle);
                if cursor.revision > 0 {
                    key = format!("{key}:{}", cursor.execution_key);
                }
                let task_id = ensure_question_task(
                    shared,
                    feature_id,
                    &step.id,
                    &key,
                    "Asignar agente de rescate",
                    "No hay un agente de escritura elegible y disponible para el rescate. Respondé con el id de un agente con escritura en el repositorio.",
                    &[],
                )
                .await?;
                let TaskWaitOutcome::Resolved(task) =
                    wait_for_task_resolution(shared, &task_id, cmd_rx).await?
                else {
                    return Ok(());
                };
                let agent_id = task
                    .response
                    .as_ref()
                    .and_then(|response| response.text.clone())
                    .unwrap_or_default();
                let original_id = workflow
                    .original_repair_agent(step)
                    .map(|agent| agent.id.as_str())
                    .unwrap_or("");
                let chosen = workflow.find_agent(agent_id.trim()).filter(|agent| {
                    agent.id != original_id
                        && agent.permissions == crate::workflow_model::AgentPermission::Write
                        && !agent.deliverable.requires_read_only()
                        && agent
                            .repos
                            .as_ref()
                            .is_none_or(|repos| repo_names.iter().all(|name| repos.contains(name)))
                        && shared.providers.get(&agent.provider).is_some()
                });
                let Some(agent) = chosen else {
                    block_feature_with_keyed_technical_task(
                        shared,
                        feature_id,
                        &step.id,
                        &format!("technical:rescue:{}", step.id),
                        "La asignación de rescate no corresponde a un agente elegible y disponible del workflow.",
                    )
                    .await?;
                    shared.store.clear_execution_cursor(feature_id).await?;
                    return Ok(());
                };
                start_rescue_attempt(shared, feature_id, step, cursor, agent, &open).await?;
            }
        }
        return Ok(());
    }
    let mut diagnostic = build_technical_block_diagnostic(shared, feature_id, stage, &open).await?;
    if !failed_steps.is_empty() {
        diagnostic.push_str("\n## Pasos fallidos en el intento\n");
        diagnostic.push_str(&format_failed_cursor_steps(&failed_steps));
    }
    block_feature_with_keyed_technical_task(
        shared,
        feature_id,
        step_id,
        &format!("technical:{step_id}"),
        &diagnostic,
    )
    .await?;
    shared.store.clear_execution_cursor(feature_id).await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryFailure {
    /// No step failed in the active delivery run.
    None,
    /// A new run starts at the step's `go_to`.
    Retried,
    Blocked,
}

/// Applies the failure rule of the step that failed in the active delivery run:
/// a new run from `go_to`, or a technical block once the limit of this revision is
/// used. It reads only durable rows, so a restart after the failure decides the same.
pub(crate) async fn apply_delivery_failure(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    cursor: &ExecutionCursorRecord,
    steps: &[store::FeatureStepRecord],
) -> Result<DeliveryFailure, EngineError> {
    if cursor.kind != "delivery_revision" {
        return Ok(DeliveryFailure::None);
    }
    let Some((failed_idx, failed)) = workflow.steps.iter().enumerate().find_map(|(idx, step)| {
        steps
            .iter()
            .find(|record| {
                record.step_id == step.id
                    && record.cycle == cursor.visible_cycle
                    && record.execution_key == cursor.execution_key
                    && record.status == StepStatus::Failed
            })
            .map(|record| (idx, record))
    }) else {
        return Ok(DeliveryFailure::None);
    };
    let mut used = delivery_failures(steps, cursor.revision);
    // `plan_after_failure` expects the count before this failure.
    if let Some(count) = used.get_mut(&failed.step_id) {
        *count = count.saturating_sub(1);
    }
    let reason = match plan_after_failure(workflow, failed_idx, &used, &step_findings(failed)) {
        PlannerDecision::RunStep { step_index, .. } => {
            put_cursor(
                shared,
                feature_id,
                &next_delivery_key(steps, cursor.revision),
                cursor.revision,
                step_index,
                usize::try_from(cursor.end_step_index).unwrap_or(0),
                cursor.visible_cycle,
                "delivery_revision",
                &cursor.agent_id,
            )
            .await?;
            return Ok(DeliveryFailure::Retried);
        }
        PlannerDecision::Block { reason, .. } => reason,
        PlannerDecision::Complete | PlannerDecision::CursorFinished => {
            format!("No hay un paso para reintentar '{}'.", failed.step_id)
        }
    };
    block_feature_with_keyed_technical_task(
        shared,
        feature_id,
        &failed.step_id,
        &format!("technical:{}:delivery:{}", failed.step_id, cursor.revision),
        &format!("Revisión de entrega {}: {reason}", cursor.revision),
    )
    .await?;
    // The cursor stays: resuming runs the revision again under a new key.
    Ok(DeliveryFailure::Blocked)
}

async fn failed_steps_in_cursor(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    cursor: &ExecutionCursorRecord,
) -> Result<Vec<(String, String)>, EngineError> {
    let steps_state = shared.store.list_feature_steps(feature_id).await?;
    let resume = usize::try_from(cursor.resume_step_index).unwrap_or(0);
    let end = usize::try_from(cursor.end_step_index)
        .unwrap_or(0)
        .min(workflow.steps.len().saturating_sub(1));
    let mut failed = Vec::new();
    for idx in resume..=end {
        let Some(step) = workflow.steps.get(idx) else {
            break;
        };
        if reuses_approval(workflow, &steps_state, idx) {
            continue;
        }
        let rec = steps_state.iter().find(|rec| {
            rec.step_id == step.id
                && rec.cycle == cursor.visible_cycle
                && rec.execution_key == cursor.execution_key
        });
        match rec {
            Some(record) if matches!(record.status, StepStatus::Done | StepStatus::Skipped) => {}
            Some(record) => {
                let detail = record
                    .findings_json
                    .clone()
                    .unwrap_or_else(|| format!("estado {}", record.status.as_str()));
                failed.push((step.id.clone(), detail));
            }
            None => {
                failed.push((step.id.clone(), "paso no completado".to_owned()));
            }
        }
    }
    Ok(failed)
}

fn format_failed_cursor_steps(failed: &[(String, String)]) -> String {
    failed
        .iter()
        .map(|(step_id, detail)| format!("- {step_id}: {detail}\n"))
        .collect()
}

fn select_available_rescue_agent<'a>(
    shared: &EngineShared,
    workflow: &'a Workflow,
    step: &Step,
    repo_names: &[String],
) -> Option<&'a crate::workflow_model::AgentDef> {
    if let Some(configured) = step
        .on_failure
        .as_ref()
        .and_then(|rule| rule.escalate_to.as_deref())
    {
        let agent = workflow.find_agent(configured)?;
        return (shared.providers.get(&agent.provider).is_some()
            && repo_names
                .iter()
                .all(|name| workflow.select_rescue_agent(step, name).is_ok()))
        .then_some(agent);
    }
    let original = workflow.original_repair_agent(step);
    let original_id = original.map(|agent| agent.id.as_str()).unwrap_or("");
    let original_provider = original.map(|agent| agent.provider.as_str()).unwrap_or("");
    let original_model = original.and_then(|agent| agent.model.as_deref());
    workflow.agents.iter().find(|agent| {
        agent.id != original_id
            && agent.permissions == crate::workflow_model::AgentPermission::Write
            && !agent.deliverable.requires_read_only()
            && agent
                .repos
                .as_ref()
                .is_none_or(|repos| repo_names.iter().all(|name| repos.contains(name)))
            && (agent.provider != original_provider || agent.model.as_deref() != original_model)
            && shared.providers.get(&agent.provider).is_some()
    })
}

async fn start_rescue_attempt(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    cursor: &ExecutionCursorRecord,
    agent: &crate::workflow_model::AgentDef,
    open: &[OpenFinding],
) -> Result<(), EngineError> {
    let key = format!(
        "{}:rescue",
        cursor.execution_key.trim_end_matches(":focused")
    );
    let summary = open
        .iter()
        .map(|finding| format!("{} {}", finding.id, finding.title))
        .collect::<Vec<_>>()
        .join("; ");
    shared
        .store
        .upsert_repair_attempt(&RepairAttemptRecord {
            id: String::new(),
            feature_id: feature_id.to_owned(),
            repo_id: open
                .first()
                .map(|finding| finding.repo_id.clone())
                .unwrap_or_default(),
            step_id: step.id.clone(),
            cycle: cursor.visible_cycle,
            execution_key: key.clone(),
            stage: "rescue".to_owned(),
            agent_id: agent.id.clone(),
            provider: agent.provider.clone(),
            model: agent.model.clone(),
            status: "running".to_owned(),
            findings_json: serde_json::to_string(
                &open
                    .iter()
                    .map(|finding| finding.id.clone())
                    .collect::<Vec<_>>(),
            )?,
            summary: shared.redactor.redact(&summary),
            started_at: Some(now_rfc3339()),
            finished_at: None,
        })
        .await?;
    put_cursor(
        shared,
        feature_id,
        &key,
        cursor.revision,
        usize::try_from(cursor.resume_step_index).unwrap_or(0),
        usize::try_from(cursor.end_step_index).unwrap_or(0),
        cursor.visible_cycle,
        "repair_rescue",
        &agent.id,
    )
    .await?;
    crate::feature_runner::emit_feature_event(
        shared,
        feature_id,
        protocol::FeatureEventKind::Escalation,
        json!({
            "repoId": open.first().map(|finding| finding.repo_id.as_str()).unwrap_or(""),
            "stepId": step.id,
            "cycle": cursor.visible_cycle,
            "execution": key,
            "stage": "rescue",
            "agent": agent.id,
            "findings": open.iter().map(|finding| &finding.id).collect::<Vec<_>>(),
            "result": "started"
        }),
    )
    .await?;
    Ok(())
}

async fn build_technical_block_diagnostic(
    shared: &EngineShared,
    feature_id: &str,
    stage: &str,
    open: &[OpenFinding],
) -> Result<String, EngineError> {
    let attempts = shared.store.list_repair_attempts(feature_id).await?;
    let responses = shared.store.list_finding_responses(feature_id).await?;
    let attempt = if stage == "rescue" {
        "El rescate"
    } else {
        "El intento enfocado"
    };
    let mut out = format!(
        "{attempt} terminó con hallazgos bloqueantes o verificación fallida.\n\n## Hallazgos abiertos\n"
    );
    for finding in open {
        out.push_str(&format!(
            "- [{}] {} ({}:{}): {}. Recomendación del Reviewer: {}\n",
            finding.severity,
            finding.title,
            finding.file,
            finding.line,
            finding.detail,
            finding.recommendation
        ));
    }
    if !attempts.is_empty() || !responses.is_empty() {
        out.push_str("\n## Intentos realizados\n");
        for attempt in &attempts {
            out.push_str(&format!(
                "- Etapa {} (agente {}, provider {}, estado {}): {}\n",
                attempt.stage, attempt.agent_id, attempt.provider, attempt.status, attempt.summary
            ));
        }
        for response in &responses {
            if !open.iter().any(|finding| finding.id == response.finding_id) {
                continue;
            }
            out.push_str(&format!(
                "- Respuesta ciclo {} [{}] sobre {}: {} ({})",
                response.cycle,
                if response.execution_key.is_empty() {
                    "normal"
                } else {
                    response.execution_key.as_str()
                },
                response.finding_id,
                response.status,
                response.description
            ));
            if let Some(test) = &response.reproduction_test {
                out.push_str(&format!("; prueba: {test}"));
            }
            if let Some(res) = &response.reproduction_result {
                out.push_str(&format!(" -> {res}"));
            }
            out.push('\n');
        }
    }
    Ok(out)
}

async fn mark_attempt_status(
    shared: &EngineShared,
    feature_id: &str,
    execution_key: &str,
    status: &str,
    failure_summary: &str,
) -> Result<(), EngineError> {
    let mut attempts = shared.store.list_repair_attempts(feature_id).await?;
    if let Some(attempt) = attempts
        .iter_mut()
        .find(|attempt| attempt.execution_key == execution_key)
    {
        attempt.status = status.to_owned();
        if !failure_summary.is_empty() && !attempt.summary.ends_with(failure_summary) {
            attempt.summary.push('\n');
            attempt.summary.push_str(failure_summary);
        }
        attempt.finished_at = Some(now_rfc3339());
        shared.store.upsert_repair_attempt(attempt).await?;
    }
    Ok(())
}

async fn rescue_repos(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    review: &Step,
    open: &[OpenFinding],
    failed_verification: bool,
) -> Result<Vec<String>, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let ws = shared.store.feature_workspace(&feature.id).await?;
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    let original_scope = workflow
        .original_repair_agent(review)
        .and_then(|agent| agent.repos.as_ref());
    Ok(ws
        .repositories
        .into_iter()
        .filter(|repo| {
            open.iter().any(|finding| finding.repo_id == repo.id)
                || (failed_verification
                    && original_scope.is_none_or(|names| names.contains(&repo.name))
                    && worktrees
                        .iter()
                        .any(|wt| wt.repo_id == repo.id && wt.state == WorktreeState::Active))
        })
        .map(|repo| repo.name)
        .collect())
}

async fn mark_visible_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    cycle: u32,
    status: StepStatus,
) -> Result<(), EngineError> {
    let index = workflow
        .step_index(&step.id)
        .and_then(|idx| i64::try_from(idx).ok())
        .unwrap_or(0);
    shared
        .store
        .upsert_feature_step(UpsertFeatureStep {
            feature_id: feature_id.to_owned(),
            step_index: index,
            step_id: step.id.clone(),
            cycle,
            execution_key: String::new(),
            status,
            output_json: None,
            findings_json: None,
        })
        .await?;
    Ok(())
}

pub(crate) async fn collect_manual_items(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Vec<ManualItem>, EngineError> {
    let mut by_id: BTreeMap<String, ManualItem> = BTreeMap::new();
    for pending in crate::evidence::pending_manual_checks(&shared.store, feature_id).await? {
        let steps: Vec<String> = pending
            .steps
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect();
        match by_id.entry(pending.criterion_id.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(ManualItem {
                    criterion_id: pending.criterion_id,
                    repo_id: pending.repo_id,
                    steps_json: json!(steps).to_string(),
                    expected_result: pending.expected,
                    reason: Some(pending.reason),
                });
            }
            // The checklist has one row per criterion: join the steps of every repository.
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let item = entry.get_mut();
                let mut all: Vec<String> =
                    serde_json::from_str(&item.steps_json).unwrap_or_default();
                all.extend(steps);
                item.steps_json = json!(all).to_string();
                if item.expected_result != pending.expected {
                    item.expected_result =
                        format!("{}\n{}", item.expected_result, pending.expected);
                }
                item.repo_id = None;
            }
        }
    }
    let steps = shared.store.list_feature_steps(feature_id).await?;
    for step in steps {
        let Some(raw) = step.output_json else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let mut discovered = Vec::new();
        walk_manual(&value, &mut discovered);
        for item in discovered {
            by_id.insert(item.criterion_id.clone(), item);
        }
    }
    Ok(by_id.into_values().collect())
}

fn walk_manual(value: &Value, items: &mut Vec<ManualItem>) {
    if let Some(list) = value.get("manualPending").and_then(Value::as_array) {
        for item in list {
            push_manual_item(item, items);
        }
    }
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if key != "manualPending" {
                    walk_manual(child, items);
                }
            }
        }
        Value::Array(list) => {
            for child in list {
                walk_manual(child, items);
            }
        }
        _ => {}
    }
}

fn push_manual_item(item: &Value, items: &mut Vec<ManualItem>) {
    let Some(id) = item.get("criterionId").and_then(Value::as_str) else {
        return;
    };
    if id.trim().is_empty() {
        return;
    }
    let steps = item
        .get("steps")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    items.push(ManualItem {
        criterion_id: id.to_owned(),
        repo_id: item
            .get("repoId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        steps_json: steps.to_string(),
        expected_result: item
            .get("expected")
            .and_then(Value::as_str)
            .unwrap_or("verificación manual")
            .to_owned(),
        reason: item
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
    });
}

pub(crate) async fn is_revision_settled_for_execution(
    shared: &EngineShared,
    feature_id: &str,
    execution_key: &str,
) -> Result<Option<u32>, EngineError> {
    if let Some(current) = shared.store.current_delivery_revision(feature_id).await?
        && matches!(current.status.as_str(), "confirmed" | "waived")
        && (execution_key.is_empty()
            || delivery_revision_of(execution_key) == Some(current.revision))
    {
        return Ok(Some(current.revision));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finish_pr_checklist(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    _cycle: u32,
    execution_key: &str,
    prs: &[(String, PrRef)],
    items: &[ManualItem],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    if let Some(settled_rev) =
        is_revision_settled_for_execution(shared, feature_id, execution_key).await?
    {
        return Ok(InternalStepOutcome::Passed {
            output: Some(json!({ "prs": prs.len(), "revision": settled_rev })),
        });
    }
    let revision = ensure_revision(shared, feature_id, items, None).await?;
    let revision_prs = prs
        .iter()
        .map(|(repo_id, pr)| (repo_id.clone(), pr.number))
        .collect::<Vec<_>>();
    shared
        .store
        .record_revision_prs(feature_id, revision, &revision_prs)
        .await?;
    if items.is_empty() {
        if let Some(current) = shared.store.current_delivery_revision(feature_id).await?
            && current.revision == revision
            && current.status == "active"
        {
            shared
                .store
                .insert_delivery_revision(&DeliveryRevisionRecord {
                    status: "confirmed".to_owned(),
                    ..current
                })
                .await?;
        }
        return Ok(InternalStepOutcome::Passed {
            output: Some(json!({ "prs": prs.len(), "revision": revision })),
        });
    }
    let gh = GhCli::new(shared.git_config.clone());
    let notice = render_do_not_merge_notice(
        &items
            .iter()
            .map(|item| item.criterion_id.clone())
            .collect::<Vec<_>>(),
    );
    for (repo_id, pr) in prs {
        shared
            .store
            .ensure_pr_reconciliation(&PrReconciliationRecord {
                feature_id: feature_id.to_owned(),
                revision,
                repo_id: repo_id.clone(),
                pr_number: pr.number,
                action: "apply_notice".to_owned(),
                status: "pending".to_owned(),
                notice_json: Some(notice.clone()),
            })
            .await?;
    }
    apply_pending_notices(shared, feature_id, &gh).await?;
    if !shared
        .store
        .list_pending_pr_reconciliations(feature_id)
        .await?
        .is_empty()
    {
        return Ok(InternalStepOutcome::Crashed);
    }
    if manual_step_after(workflow, step) {
        return Ok(InternalStepOutcome::Passed {
            output: Some(json!({ "revision": revision })),
        });
    }
    wait_manual_task(shared, feature_id, step, revision, items, cmd_rx).await
}

pub(crate) async fn execute_manual_step(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    step: &Step,
    cycle: u32,
    execution_key: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    if execution_key.is_empty()
        && let Some(legacy) = shared
            .store
            .find_task_by_logical_key(feature_id, &format!("manual:{}:{cycle}", step.id))
            .await?
    {
        return Ok(
            match wait_for_task_resolution(shared, &legacy.id, cmd_rx).await? {
                TaskWaitOutcome::Resolved(task) => {
                    let response = task.response.unwrap_or_default();
                    if response.selected_option.as_deref() == Some("reject") {
                        InternalStepOutcome::Failed {
                            findings: vec![
                                response
                                    .text
                                    .unwrap_or_else(|| "Verificación manual rechazada.".to_owned()),
                            ],
                        }
                    } else {
                        InternalStepOutcome::Passed { output: None }
                    }
                }
                TaskWaitOutcome::Paused => InternalStepOutcome::Paused,
                TaskWaitOutcome::Cancelled => InternalStepOutcome::Cancelled,
            },
        );
    }
    if let Some(settled_rev) =
        is_revision_settled_for_execution(shared, feature_id, execution_key).await?
    {
        return Ok(InternalStepOutcome::Passed {
            output: Some(json!({ "revision": settled_rev })),
        });
    }
    let items = collect_manual_items(shared, feature_id).await?;
    if items.is_empty() || pr_step_after(workflow, step) {
        return Ok(InternalStepOutcome::Passed { output: None });
    }
    let revision = ensure_revision(shared, feature_id, &items, None).await?;
    wait_manual_task(shared, feature_id, step, revision, &items, cmd_rx).await
}

fn pr_step_after(workflow: &Workflow, step: &Step) -> bool {
    let Some(idx) = workflow.step_index(&step.id) else {
        return false;
    };
    workflow.steps.iter().skip(idx + 1).any(|candidate| {
        matches!(
            candidate.kind,
            StepKind::Kern {
                kern: crate::workflow_model::KernStepKind::PullRequest
            }
        )
    })
}

fn manual_step_after(workflow: &Workflow, step: &Step) -> bool {
    let Some(idx) = workflow.step_index(&step.id) else {
        return false;
    };
    workflow.steps.iter().skip(idx + 1).any(|candidate| {
        matches!(
            candidate.kind,
            StepKind::Kern {
                kern: crate::workflow_model::KernStepKind::ManualVerification
            }
        )
    })
}

async fn ensure_revision(
    shared: &EngineShared,
    feature_id: &str,
    items: &[ManualItem],
    reason: Option<String>,
) -> Result<u32, EngineError> {
    if let Some(current) = shared.store.current_delivery_revision(feature_id).await?
        && current.status == "active"
    {
        let existing = shared
            .store
            .list_checklist(feature_id, current.revision)
            .await?;
        if existing.is_empty() && !items.is_empty() {
            replace_items(shared, feature_id, current.revision, items).await?;
        }
        return Ok(current.revision);
    }
    let next = shared
        .store
        .current_delivery_revision(feature_id)
        .await?
        .map(|revision| revision.revision.saturating_add(1))
        .unwrap_or(1);
    shared
        .store
        .insert_delivery_revision(&DeliveryRevisionRecord {
            feature_id: feature_id.to_owned(),
            revision: next,
            status: "active".to_owned(),
            reason,
            waiver_reason: None,
            created_at: now_rfc3339(),
        })
        .await?;
    if next > 1 {
        shared
            .store
            .supersede_revisions_before(feature_id, next)
            .await?;
    }
    replace_items(shared, feature_id, next, items).await?;
    Ok(next)
}

async fn replace_items(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
    items: &[ManualItem],
) -> Result<(), EngineError> {
    let rows = items
        .iter()
        .map(|item| ChecklistItemRecord {
            id: String::new(),
            feature_id: feature_id.to_owned(),
            revision,
            criterion_id: item.criterion_id.clone(),
            repo_id: item.repo_id.clone(),
            steps_json: item.steps_json.clone(),
            expected_result: item.expected_result.clone(),
            reason: item.reason.clone(),
            status: "pending".to_owned(),
            detail: None,
        })
        .collect::<Vec<_>>();
    shared
        .store
        .replace_checklist(feature_id, revision, &rows)
        .await?;
    Ok(())
}

fn render_manual_item(item: &ManualItem) -> String {
    let steps = match serde_json::from_str::<Value>(&item.steps_json) {
        Ok(Value::Array(list)) => list,
        Ok(Value::Null) | Err(_) => Vec::new(),
        Ok(single) => vec![single],
    };
    let mut out = format!(
        "- **{}**\n  - Motivo: {}\n",
        item.criterion_id,
        item.reason.as_deref().unwrap_or("verificación manual")
    );
    if steps.is_empty() {
        out.push_str(
            "  - Pasos: probá el criterio en el entorno real y compará con el resultado esperado.\n",
        );
    } else {
        out.push_str("  - Pasos:\n");
        for (idx, step) in steps.iter().enumerate() {
            let text = step
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| step.to_string());
            out.push_str(&format!("    {}. {text}\n", idx + 1));
        }
    }
    out.push_str(&format!(
        "  - Resultado esperado: {}\n",
        item.expected_result
    ));
    out
}

async fn wait_manual_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &Step,
    revision: u32,
    items: &[ManualItem],
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<InternalStepOutcome, EngineError> {
    let checklist = shared.store.list_checklist(feature_id, revision).await?;
    if !checklist.is_empty()
        && checklist
            .iter()
            .all(|item| matches!(item.status.as_str(), "confirmed" | "waived"))
    {
        return Ok(InternalStepOutcome::Passed {
            output: Some(json!({ "revision": revision })),
        });
    }
    let key = format!("manual:{revision}");
    let instructions = items
        .iter()
        .map(render_manual_item)
        .collect::<Vec<_>>()
        .join("\n");
    let task_id = ensure_question_task(
        shared,
        feature_id,
        &step.id,
        &key,
        "Verificación manual",
        &format!("Revisión {revision}.\n\n{instructions}"),
        &[
            ("confirm", "Confirmar checklist"),
            ("reject", "Rechazar un criterio"),
            ("change", "Pedir un cambio"),
            ("waive", "Completar con dispensa"),
        ],
    )
    .await?;
    // The task kind for the checklist is manual verification. ensure_question_task
    // stores a question when options are the dispute set. Recreate is avoided:
    // the logical key is unique while pending, so an existing row is reused.
    let task = shared.store.get_human_task(&task_id).await?;
    if task.status == HumanTaskStatus::Pending && task.kind != HumanTaskKind::ManualVerification {
        // Leave the pending task. The feature commands resolve it with the same key.
    }
    match wait_for_task_resolution(shared, &task_id, cmd_rx).await? {
        TaskWaitOutcome::Resolved(task) => {
            let option = task
                .response
                .as_ref()
                .and_then(|response| response.selected_option.clone())
                .unwrap_or_default();
            if matches!(option.as_str(), "reject" | "change") {
                return Ok(InternalStepOutcome::Rewind);
            }
            Ok(InternalStepOutcome::Passed {
                output: Some(json!({ "revision": revision, "option": option })),
            })
        }
        TaskWaitOutcome::Paused => Ok(InternalStepOutcome::Paused),
        TaskWaitOutcome::Cancelled => Ok(InternalStepOutcome::Cancelled),
    }
}

async fn ensure_question_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &str,
    logical_key: &str,
    title: &str,
    instructions: &str,
    options: &[(&str, &str)],
) -> Result<String, EngineError> {
    if let Some(existing) = shared
        .store
        .find_task_by_logical_key(feature_id, logical_key)
        .await?
    {
        return Ok(existing.id);
    }
    let kind = if logical_key.starts_with("manual:") {
        HumanTaskKind::ManualVerification
    } else {
        HumanTaskKind::Question
    };
    let created = shared
        .store
        .create_human_task_with_key(
            store::NewHumanTask {
                feature_id: feature_id.to_owned(),
                step: step.to_owned(),
                kind,
                title: title.to_owned(),
                instructions_md: shared.redactor.redact(instructions),
                options: options
                    .iter()
                    .map(|(id, label)| HumanTaskOption {
                        id: (*id).to_owned(),
                        label: (*label).to_owned(),
                        description: None,
                    })
                    .collect(),
                expected_response: "Elegí una opción.".to_owned(),
            },
            Some(logical_key),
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

pub(crate) async fn resume_pr_reconciliations(
    shared: &EngineShared,
    feature_id: &str,
    cmd_rx: &mut mpsc::Receiver<RunnerCommand>,
) -> Result<bool, EngineError> {
    let _gate = shared.lifecycle_gate(feature_id).await;
    if !matches!(
        shared.store.get_feature(feature_id).await?.status.as_str(),
        "running" | "waiting_for_user"
    ) {
        return Ok(true);
    }
    let outcome = match reconcile_delivery(shared, feature_id).await {
        Err(EngineError::Git(error)) => {
            let awaiting_confirmation = shared
                .store
                .list_pending_pr_reconciliations(feature_id)
                .await?
                .iter()
                .any(|row| row.action == "clear_notice");
            if !awaiting_confirmation {
                return Err(error.into());
            }
            tracing::warn!(%feature_id, error = %shared.redactor.redact(&error.to_string()), "delivery confirmation remains pending");
            Ok(false)
        }
        outcome => outcome,
    }?;
    if !outcome {
        cmd_rx.close();
    }
    Ok(outcome)
}

async fn reconcile_delivery(shared: &EngineShared, feature_id: &str) -> Result<bool, EngineError> {
    let gh = GhCli::new(shared.git_config.clone());
    apply_pending_notices(shared, feature_id, &gh).await?;
    if !shared
        .store
        .list_pending_pr_reconciliations(feature_id)
        .await?
        .is_empty()
    {
        return Ok(false);
    }
    if !shared.store.manual_confirmation_ready(feature_id).await? {
        return Ok(true);
    }
    if shared.should_crash(&CrashPoint::BeforeManualConfirmationFinalized) {
        return Ok(false);
    }
    if let Some(receipt) = shared
        .store
        .finish_manual_confirmation(feature_id, &shared.redactor)
        .await?
    {
        if shared.should_crash(&CrashPoint::AfterManualConfirmationFinalized) {
            return Ok(false);
        }
        publish_delivery_decision(shared, receipt);
    }
    Ok(true)
}

async fn apply_pending_notices(
    shared: &EngineShared,
    feature_id: &str,
    gh: &GhCli,
) -> Result<(), EngineError> {
    let pending = shared
        .store
        .list_pending_pr_reconciliations(feature_id)
        .await?;
    if pending.is_empty() {
        return Ok(());
    }
    let worktrees = shared.store.list_feature_worktrees(feature_id).await?;
    for (index, row) in pending.iter().enumerate() {
        let Some(wt) = worktrees.iter().find(|wt| wt.repo_id == row.repo_id) else {
            continue;
        };
        let path = PathBuf::from(&wt.path);
        let current = gh.pull_request_body(&path, row.pr_number).await?;
        let updated = if row.action == "clear_notice" {
            remove_delimited_block(&current, DO_NOT_MERGE_START, DO_NOT_MERGE_END)
        } else {
            let notice = row
                .notice_json
                .clone()
                .unwrap_or_else(|| render_do_not_merge_notice(&["verificación manual".to_owned()]));
            upsert_delimited_block(
                &current,
                DO_NOT_MERGE_START,
                DO_NOT_MERGE_END,
                &notice,
                true,
            )
        };
        if updated != current {
            gh.set_pull_request_body(&path, row.pr_number, &updated)
                .await?;
        }
        shared
            .store
            .mark_pr_reconciliation_done(
                feature_id,
                row.revision,
                &row.repo_id,
                row.pr_number,
                &row.action,
            )
            .await?;
        if index == 0
            && pending.len() > 1
            && shared.should_crash(&CrashPoint::AfterPrNoticeEdited {
                repo_id: row.repo_id.clone(),
            })
        {
            return Ok(());
        }
    }
    Ok(())
}

async fn delivery_revision_cursor(
    shared: &EngineShared,
    feature_id: &str,
    current_revision: u32,
) -> Result<(ExecutionCursorRecord, String), EngineError> {
    let wf = shared
        .store
        .get_feature_workflow(feature_id)
        .await?
        .ok_or_else(|| EngineError::InvalidState("la feature no tiene workflow".to_owned()))?;
    let workflow: Workflow = serde_json::from_str(&wf.model_json)?;
    let Some((resume, step, agent_id)) =
        workflow.steps.iter().enumerate().find_map(|(index, step)| {
            let StepKind::Agent { agent_id } = &step.kind else {
                return None;
            };
            workflow
                .find_agent(agent_id)
                .filter(|agent| agent.permissions == crate::workflow_model::AgentPermission::Write)
                .map(|_| (index, step, agent_id))
        })
    else {
        return Err(EngineError::InvalidState(
            "no hay un paso de desarrollo para el cambio".to_owned(),
        ));
    };
    let revision = current_revision.checked_add(1).ok_or_else(|| {
        EngineError::InvalidState("se agotaron las revisiones de entrega".to_owned())
    })?;
    let visible_cycle = shared
        .store
        .list_feature_steps(feature_id)
        .await?
        .into_iter()
        .filter(|record| record.execution_key.is_empty())
        .map(|record| record.cycle)
        .max()
        .unwrap_or(1);
    Ok((
        ExecutionCursorRecord {
            feature_id: feature_id.to_owned(),
            execution_key: format!("delivery:{revision}"),
            revision,
            resume_step_index: i64::try_from(resume).unwrap_or(0),
            end_step_index: i64::try_from(workflow.steps.len().saturating_sub(1)).unwrap_or(0),
            visible_cycle,
            kind: "delivery_revision".to_owned(),
            agent_id: agent_id.clone(),
            status: "active".to_owned(),
        },
        step.id.clone(),
    ))
}

pub(crate) async fn confirm_manual(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
) -> Result<bool, EngineError> {
    if shared.should_crash(&CrashPoint::BeforeManualConfirmationIntent) {
        return Ok(false);
    }
    shared
        .store
        .begin_manual_confirmation(feature_id, revision)
        .await
        .map_err(delivery_decision_error)?;
    if shared.should_crash(&CrashPoint::AfterManualConfirmationIntent) {
        return Ok(false);
    }
    reconcile_delivery(shared, feature_id).await
}

pub(crate) async fn reject_criterion(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
    criterion_id: &str,
    reason: &str,
) -> Result<(), EngineError> {
    if criterion_id.trim().is_empty() {
        return Err(EngineError::InvalidInput(
            "criterionId no puede estar vacío".to_owned(),
        ));
    }
    if reason.trim().is_empty() {
        return Err(EngineError::InvalidInput(
            "el motivo del rechazo no puede estar vacío".to_owned(),
        ));
    }
    let (cursor, _) = delivery_revision_cursor(shared, feature_id, revision).await?;
    let receipt = shared
        .store
        .revise_manual_delivery(
            &cursor,
            revision,
            &format!("{criterion_id}: {reason}"),
            Some((criterion_id, reason)),
            &shared.redactor,
        )
        .await
        .map_err(delivery_decision_error)?;
    publish_delivery_decision(shared, receipt);
    Ok(())
}

pub(crate) async fn request_change(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
    description: &str,
    _repo_id: Option<&str>,
) -> Result<(), EngineError> {
    if description.trim().is_empty() {
        return Err(EngineError::InvalidInput(
            "la descripción del cambio no puede estar vacía".to_owned(),
        ));
    }
    let (cursor, _) = delivery_revision_cursor(shared, feature_id, revision).await?;
    let receipt = shared
        .store
        .revise_manual_delivery(&cursor, revision, description, None, &shared.redactor)
        .await
        .map_err(delivery_decision_error)?;
    publish_delivery_decision(shared, receipt);
    Ok(())
}

pub(crate) async fn complete_as_is(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
    reason: &str,
) -> Result<(), EngineError> {
    if reason.trim().is_empty() {
        return Err(EngineError::InvalidInput(
            "el motivo de la dispensa no puede estar vacío".to_owned(),
        ));
    }
    let receipt = shared
        .store
        .waive_manual_delivery(feature_id, revision, reason, &shared.redactor)
        .await
        .map_err(delivery_decision_error)?;
    publish_delivery_decision(shared, receipt);
    Ok(())
}

pub(crate) async fn prepare_reopened_delivery(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
) -> Result<(), EngineError> {
    if !shared
        .store
        .reopen_preparation_pending(feature_id, revision)
        .await?
    {
        return Ok(());
    }
    let _gate = shared.lifecycle_gate(feature_id).await;
    let feature = shared.store.get_feature(feature_id).await?;
    if feature.status != "running" {
        return Ok(());
    }
    let ws = shared.store.feature_workspace(&feature.id).await?;
    // A delivery records only the repositories it changed, so the last PR of a
    // repository can come from an older revision.
    let mut last_prs: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for earlier in (1..revision).rev() {
        let mut found: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for (repo_id, number) in shared.store.list_revision_prs(feature_id, earlier).await? {
            found.entry(repo_id).or_default().push(number);
        }
        for (repo_id, numbers) in found {
            last_prs.entry(repo_id).or_insert(numbers);
        }
    }
    let gh = GhCli::new(shared.git_config.clone());
    let manager = WorktreeManager::new(shared.git_config.clone());
    let mut merged_bases = BTreeMap::new();
    for (repo_id, number) in last_prs
        .into_iter()
        .flat_map(|(repo_id, numbers)| numbers.into_iter().map(move |n| (repo_id.clone(), n)))
    {
        let repo = ws
            .repositories
            .iter()
            .find(|repo| repo.id == repo_id)
            .ok_or_else(|| {
                EngineError::InvalidState(format!(
                    "No se encontró el repositorio '{repo_id}' de la entrega anterior."
                ))
            })?;
        if let Some(base) = gh
            .merged_pr_base(std::path::Path::new(&repo.path), number)
            .await?
            && let Some(previous) = merged_bases.insert(repo_id, base.clone())
            && previous != base
        {
            return Err(EngineError::InvalidState(format!(
                "Los PRs integrados de '{}' tienen bases diferentes.",
                repo.name
            )));
        }
    }
    for repo in ws
        .repositories
        .iter()
        .filter(|repo| merged_bases.contains_key(&repo.id))
    {
        let Some(base) = merged_bases.get(&repo.id) else {
            continue;
        };
        let worktree = manager
            .ensure_reopen_worktree(
                WorktreeSpec {
                    workspace_slug: ws.workspace.name.clone(),
                    feature_readable_id: feature.readable_id.clone(),
                    feature_id: feature_id.to_owned(),
                    feature_slug: feature.title.clone(),
                    repo_name: repo.name.clone(),
                    repo_path: PathBuf::from(&repo.path),
                    install_cmd: repo.commands.install.clone(),
                    branch_template: None,
                },
                revision,
                base,
            )
            .await?;
        shared
            .store
            .upsert_feature_worktree(store::UpsertFeatureWorktree {
                feature_id: feature_id.to_owned(),
                repo_id: repo.id.clone(),
                path: worktree.path.to_string_lossy().into_owned(),
                branch: worktree.branch,
                base_branch: worktree.base_branch,
                base_sha: worktree.base_sha,
                manifest_fingerprint: worktree.manifest_fingerprint,
                state: WorktreeState::Active,
            })
            .await?;
    }
    shared
        .store
        .mark_reopen_prepared(feature_id, revision)
        .await?;
    Ok(())
}

pub(crate) async fn reopen_feature(
    shared: &EngineShared,
    feature_id: &str,
    revision: u32,
    reason: &str,
) -> Result<(), EngineError> {
    if reason.trim().is_empty() {
        return Err(EngineError::InvalidInput(
            "el motivo de la reapertura no puede estar vacío".to_owned(),
        ));
    }
    let (cursor, step) = delivery_revision_cursor(shared, feature_id, revision).await?;
    let receipt = shared
        .store
        .reopen_delivery(&cursor, revision, step, reason, &shared.redactor)
        .await
        .map_err(delivery_decision_error)?;
    shared
        .events
        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
            &receipt.feature,
        )));
    Ok(())
}

fn delivery_decision_error(error: store::StoreError) -> EngineError {
    match error {
        store::StoreError::InvalidState(message) => EngineError::InvalidState(message),
        store::StoreError::NotFound(message) => EngineError::NotFound(message),
        other => other.into(),
    }
}

fn publish_delivery_decision(shared: &EngineShared, receipt: store::RespondHumanTaskReceipt) {
    shared.events.publish(FeatureNotification::TaskResolved {
        task: task_record_to_protocol(receipt.task),
        feature_status: core_status_to_protocol(receipt.feature_status),
        remaining_pending_tasks: receipt.remaining_pending_tasks,
    });
}

pub(crate) async fn build_findings(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<FeatureFindingsResult, EngineError> {
    let _ = shared.store.get_feature(feature_id).await?;
    let findings = shared.store.list_findings(feature_id).await?;
    let observations = shared.store.list_observations(feature_id).await?;
    let responses = shared.store.list_finding_responses(feature_id).await?;
    let attempts = shared.store.list_repair_attempts(feature_id).await?;
    let mut rows = Vec::new();
    for finding in findings {
        let obs: Vec<_> = observations
            .iter()
            .filter(|observation| observation.finding_id == finding.finding_id)
            .cloned()
            .collect();
        let latest = obs.last();
        let related_attempts = attempts
            .iter()
            .filter(|attempt| attempt.findings_json.contains(&finding.finding_id))
            .map(attempt_info)
            .collect::<Vec<_>>();
        rows.push(FindingInfo {
            finding_id: finding.finding_id.clone(),
            repo_id: finding.repo_id.clone(),
            file: finding.file_path.clone(),
            line: latest.map(|item| item.line).unwrap_or(1),
            category: finding.category.clone(),
            title: latest
                .map(|item| item.title.clone())
                .unwrap_or_else(|| finding.title_normalized.clone()),
            severity: latest
                .map(|item| item.severity.clone())
                .unwrap_or_else(|| FindingSeverity::High.as_str().to_owned()),
            blocking: latest.is_some_and(|item| item.blocking),
            status: if finding.human_resolution.as_deref() == Some("accepted") {
                "closed".to_owned()
            } else {
                latest
                    .map(|item| item.status.clone())
                    .unwrap_or_else(|| "open".to_owned())
            },
            detail: latest.map(|item| item.detail.clone()).unwrap_or_default(),
            recommendation: latest
                .map(|item| item.recommendation.clone())
                .unwrap_or_default(),
            observations: obs
                .into_iter()
                .map(|observation| FindingObservationInfo {
                    cycle: observation.cycle,
                    execution_key: observation.execution_key,
                    severity: observation.severity,
                    line: observation.line,
                    status: observation.status,
                    decision: observation.decision,
                    decision_reason: observation.decision_reason,
                    blocking: observation.blocking,
                    created_at: observation.created_at,
                })
                .collect(),
            responses: responses
                .iter()
                .filter(|response| response.finding_id == finding.finding_id)
                .map(|response| FindingResponseInfo {
                    cycle: response.cycle,
                    execution_key: response.execution_key.clone(),
                    status: response.status.clone(),
                    description: response.description.clone(),
                    reproduction_test: response.reproduction_test.clone(),
                    reproduction_result: response.reproduction_result.clone(),
                    created_at: response.created_at.clone(),
                })
                .collect(),
            attempts: related_attempts,
        });
    }
    Ok(FeatureFindingsResult {
        feature_id: feature_id.to_owned(),
        findings: rows,
    })
}

fn attempt_info(attempt: &RepairAttemptRecord) -> RepairAttemptInfo {
    RepairAttemptInfo {
        execution_key: attempt.execution_key.clone(),
        repo_id: attempt.repo_id.clone(),
        step_id: attempt.step_id.clone(),
        cycle: attempt.cycle,
        stage: attempt.stage.clone(),
        agent_id: attempt.agent_id.clone(),
        provider: attempt.provider.clone(),
        model: attempt.model.clone(),
        status: attempt.status.clone(),
        summary: attempt.summary.clone(),
    }
}

pub(crate) async fn build_report(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<FeatureReport, EngineError> {
    let feature = shared.store.get_feature(feature_id).await?;
    let intervals = shared.store.list_time_intervals(feature_id).await?;
    let steps = shared.store.list_feature_steps(feature_id).await?;
    let attempts = shared.store.list_repair_attempts(feature_id).await?;
    let performance = shared.store.list_performance(feature_id).await?;
    let deliveries = shared.store.list_feature_deliveries(feature_id).await?;
    let cycles = shared
        .store
        .get_step_cycles(feature_id)
        .await?
        .values()
        .copied()
        .sum::<u32>();
    let revision = shared.store.current_delivery_revision(feature_id).await?;
    let rev_num = revision.as_ref().map(|item| item.revision).unwrap_or(0);
    let checklist = if let Some(revision) = &revision {
        shared
            .store
            .list_checklist(feature_id, revision.revision)
            .await?
    } else {
        Vec::new()
    };
    let criteria = collect_report_criteria(shared, feature_id, &steps, &checklist, rev_num).await?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(0))
        .unwrap_or(0);
    let clock_intervals = intervals
        .iter()
        .filter_map(|interval| {
            let started = parse_rfc3339_ms(&interval.started_at).ok()?;
            Some(kern_core::ClockInterval {
                id: interval.id.clone(),
                kind: interval.kind,
                started_at_ms: started,
                ended_at_ms: interval
                    .ended_at
                    .as_deref()
                    .and_then(|value| parse_rfc3339_ms(value).ok()),
                last_heartbeat_at_ms: interval
                    .last_heartbeat_at
                    .as_deref()
                    .and_then(|value| parse_rfc3339_ms(value).ok()),
            })
        })
        .collect();
    let status = FeatureStatus::from_str_status(&feature.status);
    let mut seen_prs = std::collections::BTreeSet::new();
    let pull_requests = deliveries
        .iter()
        .filter_map(|delivery| {
            let number = delivery.pr_number?;
            if !seen_prs.insert((delivery.repo_id.clone(), number)) {
                return None;
            }
            Some(ReportPullRequest {
                repo_id: delivery.repo_id.clone(),
                number,
                url: delivery.pr_url.clone().unwrap_or_default(),
            })
        })
        .collect();
    let report = assemble_report(ReportParts {
        feature_id: feature_id.to_owned(),
        status,
        intervals: clock_intervals,
        now_ms,
        steps: steps
            .iter()
            .map(|step| ReportStepSpan {
                step_id: step.step_id.clone(),
                step_index: step.step_index,
                started_ms: step
                    .started_at
                    .as_deref()
                    .and_then(|value| parse_rfc3339_ms(value).ok()),
                finished_ms: step
                    .finished_at
                    .as_deref()
                    .and_then(|value| parse_rfc3339_ms(value).ok()),
            })
            .collect(),
        human_interventions: shared.store.count_human_tasks(feature_id).await?,
        cycles,
        attempts: attempts.iter().map(attempt_info).collect(),
        tasks: shared
            .store
            .list_feature_tasks(feature_id)
            .await?
            .into_iter()
            .map(|task| ReportTask {
                repo_id: task.repo_id,
                task_id: task.task_id,
                title: task.title,
                cycles: task.attempts.saturating_add(1),
            })
            .collect(),
        usage: performance
            .iter()
            .map(|row| ReportUsageRow {
                repo_id: row.repo_id.clone(),
                task_id: row.task_id.clone(),
                execution_ms: row.execution_ms,
                run: format!("{}:{}:{}", row.step_id, row.cycles, row.run_key),
                agent_id: row.role.clone(),
                role: row.role.clone(),
                provider: row.provider.clone(),
                model: row.model.clone(),
                input_tokens: row.input_tokens.and_then(|value| u64::try_from(value).ok()),
                output_tokens: row
                    .output_tokens
                    .and_then(|value| u64::try_from(value).ok()),
                cache_read_tokens: row
                    .cache_read_tokens
                    .and_then(|value| u64::try_from(value).ok()),
                cache_write_tokens: row
                    .cache_write_tokens
                    .and_then(|value| u64::try_from(value).ok()),
                cost_usd: row.cost_usd,
            })
            .collect(),
        pull_requests,
        criteria,
        waiver_reason: revision
            .as_ref()
            .and_then(|item| item.waiver_reason.clone()),
        delivery_revision: rev_num,
    })
    .map_err(EngineError::InvalidState)?;
    Ok(report)
}

async fn collect_report_criteria(
    shared: &EngineShared,
    feature_id: &str,
    steps: &[store::FeatureStepRecord],
    checklist: &[ChecklistItemRecord],
    revision: u32,
) -> Result<Vec<ReportCriterion>, EngineError> {
    let mut by_id: BTreeMap<String, ReportCriterion> = BTreeMap::new();
    if let Some(brief) = shared.store.get_feature_brief(feature_id, None).await?
        && let Ok(parsed) = serde_json::from_str::<protocol::Brief>(&brief.brief_json)
    {
        for criterion in parsed.acceptance_criteria {
            by_id.insert(
                criterion.id.clone(),
                ReportCriterion {
                    criterion_id: criterion.id,
                    revision,
                    status: "pending".to_owned(),
                    evidence: None,
                    reason: None,
                },
            );
        }
    }
    // Only the last run of each step counts: evidence from a run that a later one
    // replaced does not describe the current code.
    for step in newest_records(steps) {
        if step.status != StepStatus::Done {
            continue;
        }
        let Some(raw) = step.output_json.as_deref() else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let evidence = value.get("evidence").unwrap_or(&value);
        if let Some(list) = evidence.get("criteria").and_then(Value::as_array) {
            for item in list {
                let Some(id) = item.get("criterionId").and_then(Value::as_str) else {
                    continue;
                };
                if id.trim().is_empty() {
                    continue;
                }
                let status = item
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
                    .to_owned();
                let ev_text = item.get("evidence").filter(|v| !v.is_null()).and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| Some(v.to_string()))
                });
                let reason = item
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                by_id.insert(
                    id.to_owned(),
                    ReportCriterion {
                        criterion_id: id.to_owned(),
                        revision,
                        status,
                        evidence: ev_text,
                        reason,
                    },
                );
            }
        }
    }
    for item in checklist {
        by_id.insert(
            item.criterion_id.clone(),
            ReportCriterion {
                criterion_id: item.criterion_id.clone(),
                revision: item.revision,
                status: item.status.clone(),
                evidence: (item.status == "confirmed").then(|| item.expected_result.clone()),
                reason: item.detail.clone().or_else(|| item.reason.clone()),
            },
        );
    }
    Ok(by_id.into_values().collect())
}

trait StatusParse {
    fn from_str_status(raw: &str) -> Self;
}

impl StatusParse for FeatureStatus {
    fn from_str_status(raw: &str) -> Self {
        match raw {
            "waiting_for_user" => FeatureStatus::WaitingForUser,
            "paused" => FeatureStatus::Paused,
            "blocked" => FeatureStatus::Blocked,
            "interrupted" => FeatureStatus::Interrupted,
            "completed" => FeatureStatus::Completed,
            "failed" => FeatureStatus::Failed,
            "cancelled" => FeatureStatus::Cancelled,
            _ => FeatureStatus::Running,
        }
    }
}
