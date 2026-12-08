//! Selects evidence for a single repository and review execution.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use store::{FeatureStepRecord, Repository, StepStatus};

use crate::step_planner::required_cycle_for_step;
use crate::workflow_model::{
    AgentPermission, ApprovalKind, Deliverable, KernStepKind, StepKind, Workflow,
};

#[derive(Default)]
pub(crate) struct ReviewEvidence {
    pub(crate) plan: Option<String>,
    pub(crate) checks: Option<String>,
    pub(crate) tests: Option<String>,
    pub(crate) qa: Option<String>,
}

fn is_plan_producer(workflow: &Workflow, index: usize) -> bool {
    matches!(&workflow.steps[index].kind, StepKind::Agent { agent_id }
        if workflow.find_agent(agent_id).is_some_and(|agent| agent.deliverable == Deliverable::Plan))
}

fn completed_before(record: &FeatureStepRecord, checkpoint: &FeatureStepRecord) -> bool {
    match (
        record.finished_at.as_deref(),
        checkpoint.started_at.as_deref(),
    ) {
        (Some(finished), Some(started)) => finished <= started,
        _ => record.id < checkpoint.id,
    }
}

pub(crate) fn plan_runs_before_approval<'a>(
    workflow: &Workflow,
    steps: &'a [FeatureStepRecord],
    approval: &FeatureStepRecord,
) -> Vec<&'a FeatureStepRecord> {
    let Some(approval_index) = workflow.step_index(&approval.step_id) else {
        return Vec::new();
    };
    workflow.steps[..approval_index]
        .iter()
        .enumerate()
        .filter(|(index, _)| is_plan_producer(workflow, *index))
        .filter_map(|(_, producer)| {
            steps
                .iter()
                .filter(|run| {
                    run.step_id == producer.id
                        && run.status == StepStatus::Done
                        && (run.execution_key.is_empty()
                            || run.execution_key == approval.execution_key)
                        && completed_before(run, approval)
                })
                .max_by_key(|run| (&run.finished_at, &run.id))
        })
        .collect()
}

fn scoped_output(value: Value, repo: &Repository, single_repo: bool) -> Option<Value> {
    let matches_repo = |entry: &Value| {
        entry.get("repoId").and_then(Value::as_str) == Some(repo.id.as_str())
            || entry.get("repoName").and_then(Value::as_str) == Some(repo.name.as_str())
    };
    let entry = if let Some(repos) = value
        .get("repos")
        .or_else(|| value.pointer("/evidence/repos"))
    {
        if let Some(items) = repos.as_array() {
            items.iter().find(|item| matches_repo(item))?.clone()
        } else {
            repos
                .get(&repo.id)
                .or_else(|| repos.get(&repo.name))?
                .clone()
        }
    } else if let Some(repo_id) = value.get("repoId") {
        if repo_id.as_str() != Some(repo.id.as_str()) {
            return None;
        }
        value
    } else if value.get("repoName").is_some() {
        if !matches_repo(&value) {
            return None;
        }
        value
    } else {
        if !single_repo {
            return None;
        }
        value
    };
    if let Some(output) = entry
        .get("structuredOutput")
        .filter(|output| !output.is_null())
    {
        return Some(output.clone());
    }
    if let Some(text) = entry.get("finalText").and_then(Value::as_str) {
        return Some(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned())));
    }
    Some(entry)
}

fn record_output(record: &FeatureStepRecord) -> Option<Value> {
    serde_json::from_str(record.output_json.as_deref()?).ok()
}

fn approved_plan(
    workflow: &Workflow,
    steps: &[FeatureStepRecord],
    review_index: usize,
    execution_key: &str,
    repo: &Repository,
    single_repo: bool,
) -> Option<String> {
    let approval = steps
        .iter()
        .filter(|record| {
            record.status == StepStatus::Done
                && (record.execution_key.is_empty() || record.execution_key == execution_key)
                && workflow.step_index(&record.step_id).is_some_and(|index| {
                    index < review_index
                        && matches!(
                            workflow.steps[index].kind,
                            StepKind::Approval {
                                approval: ApprovalKind::Plan,
                                ..
                            }
                        )
                })
        })
        .max_by_key(|record| (&record.finished_at, &record.id))?;
    let output = record_output(approval);
    let runs = match output
        .as_ref()
        .and_then(|value| value.get("planStepRuns"))
        .and_then(Value::as_array)
    {
        Some(ids) => ids
            .iter()
            .filter_map(|id| {
                steps
                    .iter()
                    .find(|record| Some(record.id.as_str()) == id.as_str())
            })
            .collect(),
        None => plan_runs_before_approval(workflow, steps, approval),
    };
    let plans = runs
        .into_iter()
        .filter_map(|run| {
            let value = scoped_output(record_output(run)?, repo, single_repo)?;
            let plan = value
                .pointer("/evidence/plan")
                .or_else(|| value.get("plan"))
                .unwrap_or(&value);
            Some(json!({"stepId": run.step_id, "plan": plan}))
        })
        .collect::<Vec<_>>();
    (!plans.is_empty()).then(|| {
        json!({
            "approvalStepId": approval.step_id,
            "approvalTaskId": output.as_ref().and_then(|value| value.get("taskId")),
            "plans": plans,
        })
        .to_string()
    })
}

pub(crate) struct ReviewRun<'a> {
    pub(crate) workflow: &'a Workflow,
    pub(crate) steps: &'a [FeatureStepRecord],
    pub(crate) failure_cycles: &'a BTreeMap<String, u32>,
    pub(crate) review_index: usize,
    pub(crate) cycle: u32,
    pub(crate) execution_key: &'a str,
    pub(crate) single_repo: bool,
}

impl ReviewRun<'_> {
    pub(crate) fn evidence_for(&self, repo: &Repository) -> ReviewEvidence {
        let mut checks = Vec::new();
        let mut tests = Vec::new();
        let mut qa = Vec::new();
        let first_applicable = self.workflow.steps[..self.review_index]
            .iter()
            .rposition(|step| {
                matches!(&step.kind, StepKind::Agent { agent_id }
                if self.workflow.find_agent(agent_id).is_some_and(|agent|
                    agent.deliverable == Deliverable::Code
                        && agent.permissions == AgentPermission::Write
                        && agent.repos.as_ref().is_none_or(|repos| repos.contains(&repo.name))))
            })
            .unwrap_or(0);
        for (index, producer) in self.workflow.steps[..self.review_index]
            .iter()
            .enumerate()
            .skip(first_applicable)
        {
            let cycle = if self.execution_key.is_empty() {
                required_cycle_for_step(self.workflow, self.failure_cycles, index)
            } else {
                self.cycle
            };
            let Some(run) = self.steps.iter().find(|record| {
                record.step_id == producer.id
                    && record.cycle == cycle
                    && record.execution_key == self.execution_key
                    && matches!(record.status, StepStatus::Done | StepStatus::Failed)
            }) else {
                continue;
            };
            let kern = match producer.kind {
                StepKind::Kern { kern } => Some(kern),
                _ => None,
            };
            let is_check = kern == Some(KernStepKind::Checks);
            let is_test = matches!(
                kern,
                Some(KernStepKind::FunctionalTests | KernStepKind::BrowserTests)
            );
            if run.status == StepStatus::Failed {
                let mut failure =
                    json!({"stepId": producer.id, "cycle": cycle, "status": "failed"});
                if self.single_repo {
                    failure["findings"] = run
                        .findings_json
                        .as_deref()
                        .and_then(|raw| serde_json::from_str(raw).ok())
                        .unwrap_or_else(|| json!([]));
                }
                if is_check {
                    checks.push(failure.clone());
                }
                if is_test {
                    tests.push(failure);
                }
                continue;
            }
            let Some(value) =
                record_output(run).and_then(|value| scoped_output(value, repo, self.single_repo))
            else {
                continue;
            };
            let evidence = value.get("evidence").unwrap_or(&value);
            let record = |item: &Value| json!({"stepId": producer.id, "result": item});
            if let Some(item) = evidence.get("checks").or(is_check.then_some(&value)) {
                checks.push(record(item));
            }
            if let Some(item) = evidence.get("tests").or(is_test.then_some(&value)) {
                tests.push(record(item));
            }
            if let Some(item) = evidence.get("qaReport").filter(|item| !item.is_null()) {
                qa.push(record(item));
            }
        }
        let render =
            |items: Vec<Value>| (!items.is_empty()).then(|| Value::Array(items).to_string());
        ReviewEvidence {
            plan: approved_plan(
                self.workflow,
                self.steps,
                self.review_index,
                self.execution_key,
                repo,
                self.single_repo,
            ),
            checks: render(checks),
            tests: render(tests),
            qa: render(qa),
        }
    }
}
