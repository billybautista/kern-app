//! What to test again after the code changed.
//!
//! After a fix, what failed runs before anything else: if it still fails, the
//! Developer gets it back without waiting for the rest. Nothing is delivered
//! until every test step passed on the code that goes into the pull request.

use std::path::PathBuf;

use serde_json::{Value, json};
use store::review_state::ExecutionCursorRecord;
use store::{FeatureStepRecord, StepStatus};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FailedCheck;
use crate::session_services::active_worktrees;
use crate::step_planner::{failure_fingerprint, newest_records, required_cycle_for_step};
use crate::test_session::code_version;
use crate::workflow_model::{
    AgentPermission, ApprovalKind, Deliverable, KernStepKind, Step, StepKind, Workflow,
};

/// Key of the step output that holds the code a test step passed on.
const TESTED_CODE: &str = "testedCode";

/// Times a test step runs again for the delivery before the user is asked.
const MAX_DELIVERY_RERUNS: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestStep {
    Checks,
    // These three run against the services of the feature.
    Functional,
    Browser,
    Qa,
}

fn test_step(workflow: &Workflow, step: &Step) -> Option<TestStep> {
    match &step.kind {
        StepKind::Kern {
            kern: KernStepKind::Checks,
        } => Some(TestStep::Checks),
        StepKind::Kern {
            kern: KernStepKind::FunctionalTests,
        } => Some(TestStep::Functional),
        StepKind::Kern {
            kern: KernStepKind::BrowserTests,
        } => Some(TestStep::Browser),
        StepKind::Agent { agent_id } => workflow
            .find_agent(agent_id)
            .is_some_and(|agent| agent.deliverable == Deliverable::Tests)
            .then_some(TestStep::Qa),
        StepKind::Kern { .. } | StepKind::Approval { .. } => None,
    }
}

pub(crate) fn is_test_step(workflow: &Workflow, step: &Step) -> bool {
    test_step(workflow, step).is_some()
}

/// Whether a step that uses the services comes next, with nothing in between that
/// changes the code or waits for the user.
pub(crate) fn services_needed_after(workflow: &Workflow, step_index: usize) -> bool {
    for step in workflow.steps.iter().skip(step_index + 1) {
        match test_step(workflow, step) {
            Some(TestStep::Checks) => {}
            Some(TestStep::Functional | TestStep::Browser | TestStep::Qa) => return true,
            None if is_read_only(workflow, step) => {}
            None => return false,
        }
    }
    false
}

/// Whether the services may stay up while this step runs.
pub(crate) fn keeps_services(workflow: &Workflow, step_index: usize) -> bool {
    let Some(step) = workflow.steps.get(step_index) else {
        return false;
    };
    match test_step(workflow, step) {
        Some(TestStep::Functional | TestStep::Browser | TestStep::Qa) => true,
        Some(TestStep::Checks) => services_needed_after(workflow, step_index),
        None => is_read_only(workflow, step) && services_needed_after(workflow, step_index),
    }
}

fn is_read_only(workflow: &Workflow, step: &Step) -> bool {
    // A review that fixes things writes, whatever the permission of its agent.
    step.fixes.is_none()
        && matches!(&step.kind, StepKind::Agent { agent_id } if workflow
        .find_agent(agent_id)
        .is_some_and(|agent| agent.permissions != AgentPermission::Write))
}

/// Which part of a failed step to run before the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FailedWork {
    Checks(Vec<FailedCheck>),
    /// Repositories whose QA suite failed.
    QaSuites(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailedFirst {
    pub step_index: usize,
    pub cycle: u32,
    pub work: FailedWork,
    /// Fingerprint of the failure, when QA still gets a turn before the step runs
    /// in full. The same failure after a fix may be a wrong test, and only QA can
    /// correct it.
    qa_may_fix: Option<String>,
}

impl FailedFirst {
    /// Whether the failure goes back to the Developer now.
    pub(crate) fn is_final(&self, findings: &[String]) -> bool {
        self.qa_may_fix
            .as_ref()
            .is_none_or(|before| *before != failure_fingerprint(findings))
    }
}

/// The failure to look at before running `next_index`, if the last run of a later
/// test step failed and the code was fixed since then.
pub(crate) async fn failed_first(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    steps: &[FeatureStepRecord],
    cursor: Option<&ExecutionCursorRecord>,
    next_index: usize,
) -> Result<Option<FailedFirst>, EngineError> {
    if !workflow
        .steps
        .get(next_index)
        .is_some_and(|step| is_test_step(workflow, step))
    {
        return Ok(None);
    }
    // A review attempt hands its failures to the review instead of going back.
    if cursor.is_some_and(|cursor| cursor.kind != "delivery_revision") {
        return Ok(None);
    }
    let last = cursor
        .and_then(|cursor| usize::try_from(cursor.end_step_index).ok())
        .unwrap_or(usize::MAX);
    let Some((failed, step_index, kind)) =
        newest_records(steps).into_iter().rev().find_map(|record| {
            let index = workflow.step_index(&record.step_id)?;
            let kind = test_step(workflow, workflow.steps.get(index)?)?;
            (record.status == StepStatus::Failed && (next_index..=last).contains(&index))
                .then_some((record, index, kind))
        })
    else {
        return Ok(None);
    };
    let findings: Vec<String> = failed
        .findings_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();

    let work = if kind == TestStep::Qa {
        let mut repos: Vec<String> = findings
            .iter()
            .filter_map(|finding| {
                let mut parts = finding.splitn(3, '|');
                let repo = parts.next()?;
                (parts.next()? == "qa").then(|| repo.to_owned())
            })
            .filter(|repo| {
                crate::qa_session::has_test_files(&crate::qa_session::private_tests_dir(
                    &shared.data_dir,
                    feature_id,
                    repo,
                ))
            })
            .collect();
        repos.dedup();
        // When QA itself is next there is nothing to run before it.
        if repos.is_empty() || step_index == next_index {
            return Ok(None);
        }
        FailedWork::QaSuites(repos)
    } else {
        let rows = shared
            .store
            .list_verification_results(feature_id, &failed.step_id, failed.cycle)
            .await?;
        let failed_checks: Vec<FailedCheck> = rows
            .iter()
            .filter(|row| row.status == "failed")
            .filter_map(|row| {
                Some(FailedCheck {
                    repo_id: row.repo_id.clone(),
                    check: row.check_name.clone()?,
                })
            })
            .collect();
        // Nothing passed in that run: running the step in full is the same thing.
        let is_everything = !rows.iter().any(|row| row.status == "passed");
        if failed_checks.is_empty() || (step_index == next_index && is_everything) {
            return Ok(None);
        }
        FailedWork::Checks(failed_checks)
    };

    let qa_comes_before = workflow
        .steps
        .iter()
        .take(step_index)
        .skip(next_index)
        .any(|step| test_step(workflow, step) == Some(TestStep::Qa));
    let qa_may_fix = (kind == TestStep::Qa || (kind == TestStep::Browser && qa_comes_before))
        .then(|| failure_fingerprint(&findings));
    let cycle = match cursor {
        Some(cursor) => cursor.visible_cycle,
        None => {
            let cycles = shared.store.get_step_cycles(feature_id).await?;
            required_cycle_for_step(workflow, &cycles, step_index)
        }
    };
    Ok(Some(FailedFirst {
        step_index,
        cycle,
        work,
        qa_may_fix,
    }))
}

/// The code in the worktrees of the feature right now.
pub(crate) async fn current_code(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<Option<String>, EngineError> {
    let worktrees: Vec<(String, PathBuf)> = active_worktrees(&shared.store, feature_id).await?;
    let git = git::GitCli::new(shared.git_config.clone());
    Ok(code_version(&git, &worktrees).await)
}

/// Adds to the output of a test step the code it started on and the code it left.
/// They differ when the tests write files git does not ignore.
pub(crate) fn with_tested_code(
    output: Option<Value>,
    started: Option<&str>,
    finished: Option<&str>,
) -> Option<Value> {
    let (Some(started), Some(finished)) = (started, finished) else {
        return output;
    };
    let mut output = match output {
        Some(Value::Object(map)) => map,
        Some(Value::Null) | None => serde_json::Map::new(),
        Some(other) => serde_json::Map::from_iter([("output".to_owned(), other)]),
    };
    output.insert(
        TESTED_CODE.to_owned(),
        json!({ "started": started, "finished": finished }),
    );
    Some(Value::Object(output))
}

/// Step output for a prompt. The tested code is only for Kern.
pub(crate) fn output_for_prompt(raw: &str) -> Option<String> {
    let Ok(Value::Object(mut output)) = serde_json::from_str::<Value>(raw) else {
        return Some(raw.to_owned());
    };
    if output.remove(TESTED_CODE).is_none() {
        return Some(raw.to_owned());
    }
    (!output.is_empty()).then(|| Value::Object(output).to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TestedCode {
    started: String,
    finished: String,
}

fn tested_code(record: &FeatureStepRecord) -> Option<TestedCode> {
    let output: Value = serde_json::from_str(record.output_json.as_deref()?).ok()?;
    let tested = output.get(TESTED_CODE)?;
    Some(TestedCode {
        started: tested.get("started")?.as_str()?.to_owned(),
        finished: tested.get("finished")?.as_str()?.to_owned(),
    })
}

/// Whether the run of each step covers `current`. A run also covers it when the
/// only changes since then were made by other test runs, such as a report file.
fn covers(current: &str, runs: &[(usize, TestedCode)]) -> Vec<usize> {
    let mut reached = vec![current.to_owned()];
    let mut covered = Vec::new();
    loop {
        let before = covered.len();
        for (index, (step, run)) in runs.iter().enumerate() {
            if !covered.iter().any(|(seen, _)| *seen == index) && reached.contains(&run.finished) {
                covered.push((index, *step));
                reached.push(run.started.clone());
            }
        }
        if covered.len() == before {
            return covered.into_iter().map(|(_, step)| step).collect();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeliveryGate {
    Open,
    /// This test step passed on other code: run it again first.
    Rerun {
        step_index: usize,
    },
    Blocked {
        reason: String,
    },
}

pub(crate) fn is_delivery_step(step: &Step) -> bool {
    matches!(
        step.kind,
        StepKind::Approval {
            approval: ApprovalKind::Delivery,
            ..
        } | StepKind::Kern {
            kern: KernStepKind::Commit
        }
    )
}

/// Whether every test step before `next_index` passed on the current code.
/// `reruns` counts the ones this gate already asked for.
pub(crate) async fn delivery_gate(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
    steps: &[FeatureStepRecord],
    next_index: usize,
    reruns: &mut std::collections::BTreeMap<usize, u32>,
) -> Result<DeliveryGate, EngineError> {
    let mut passed = Vec::new();
    let mut runs = Vec::new();
    for (index, step) in workflow.steps.iter().enumerate().take(next_index) {
        if !is_test_step(workflow, step) {
            continue;
        }
        for record in steps
            .iter()
            .filter(|record| record.step_id == step.id && record.status == StepStatus::Done)
        {
            passed.push(index);
            runs.extend(tested_code(record).map(|run| (index, run)));
        }
    }
    passed.dedup();
    if passed.is_empty() {
        return Ok(DeliveryGate::Open);
    }
    let Some(current) = current_code(shared, feature_id).await? else {
        return Ok(DeliveryGate::Blocked {
            reason: "No se pudo leer el código de la task para confirmar que es el mismo que pasó las pruebas.".to_owned(),
        });
    };
    let covered = covers(&current, &runs);
    let Some(step_index) = passed.into_iter().find(|index| !covered.contains(index)) else {
        return Ok(DeliveryGate::Open);
    };
    let used = reruns.entry(step_index).or_insert(0);
    if *used >= MAX_DELIVERY_RERUNS {
        let step_id = &workflow.steps[step_index].id;
        return Ok(DeliveryGate::Blocked {
            reason: format!(
                "El código cambia cada vez que terminan las pruebas, así que no hay una corrida completa de '{step_id}' sobre el código final. Revisá si la app o los tests escriben archivos que git no ignora."
            ),
        });
    }
    *used += 1;
    Ok(DeliveryGate::Rerun { step_index })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn run(step: usize, started: &str, finished: &str) -> (usize, TestedCode) {
        (
            step,
            TestedCode {
                started: started.to_owned(),
                finished: finished.to_owned(),
            },
        )
    }

    #[test]
    fn a_pass_counts_only_for_the_code_it_ran_on() {
        // The checks wrote a report, so the next step started on what they left.
        let runs = [run(1, "a", "b"), run(2, "b", "b")];
        let mut covered = covers("b", &runs);
        covered.sort_unstable();
        assert_eq!(covered, vec![1, 2]);
        assert!(covers("edited", &runs).is_empty());

        // Someone edited the code between both steps: only the second one covers it.
        assert_eq!(covers("d", &[run(1, "a", "b"), run(2, "c", "d")]), vec![2]);
    }

    #[test]
    fn the_tested_code_never_reaches_a_prompt() {
        let output = with_tested_code(None, Some("a"), Some("b"))
            .unwrap()
            .to_string();
        assert_eq!(output_for_prompt(&output), None);
        let output = with_tested_code(Some(json!({"ok": true})), Some("a"), Some("b"))
            .unwrap()
            .to_string();
        assert_eq!(
            output_for_prompt(&output).as_deref(),
            Some(r#"{"ok":true}"#)
        );
        assert_eq!(output_for_prompt("plain").as_deref(), Some("plain"));
        assert_eq!(with_tested_code(None, None, Some("b")), None);
    }

    #[test]
    fn services_stay_up_only_between_tests_of_the_same_code() {
        let workflow: Workflow = crate::parse_and_validate_workflow(
            r#"
name: Sesión
description: Prueba.
repos: setter
agents:
  - {id: setter, name: Setter, provider: p, permissions: read, responsibility: Brief., deliverable: brief}
  - {id: dev, name: Dev, provider: p, permissions: write, responsibility: Code., deliverable: code}
  - {id: qa, name: QA, provider: p, permissions: write, responsibility: Tests., deliverable: tests}
steps:
  - {id: setter, agent: setter}
  - {id: brief_approval, approval: brief}
  - {id: dev, agent: dev}
  - {id: checks, kern: checks}
  - {id: functional, kern: functional_tests}
  - {id: qa, agent: qa}
  - {id: browser, kern: browser_tests}
  - {id: checks_again, kern: checks}
  - {id: delivery, approval: delivery}
"#,
            None,
        )
        .unwrap();
        let kept: Vec<&str> = workflow
            .steps
            .iter()
            .enumerate()
            .filter(|(index, _)| keeps_services(&workflow, *index))
            .map(|(_, step)| step.id.as_str())
            .collect();
        assert_eq!(kept, vec!["checks", "functional", "qa", "browser"]);
    }
}
