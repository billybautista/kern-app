//! Pure workflow step planner: decides the next step, failure back-jump,
//! technical block or completion solely from workflow + persisted checkpoints.

use std::collections::BTreeMap;

use store::{FeatureStepRecord, RepoTurnStatus, StepStatus};

use crate::workflow_model::{ApprovalKind, StepKind, Workflow};

/// Result of a step execution fed into [`plan_after_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannerDecision {
    /// Execute step at `step_index` (`step_id`) in `cycle`.
    RunStep {
        step_index: usize,
        step_id: String,
        cycle: u32,
    },
    /// Stop and block the feature with a `technical_block` Human Task.
    Block { step_id: String, reason: String },
    /// Every step in the workflow is done.
    Complete,
    /// The active execution cursor finished every step in its range.
    /// Escalation and delivery revisions use this path and do not increment cycles.
    CursorFinished,
}

/// Computes the active cycle number required for `step_index`, derived purely
/// from how many `on_failure` back-jumps covering `step_index` have fired so far.
pub fn required_cycle_for_step(
    workflow: &Workflow,
    failure_cycles: &BTreeMap<String, u32>,
    step_index: usize,
) -> u32 {
    let mut jumps = 0u32;
    for (j, step) in workflow.steps.iter().enumerate() {
        if j < step_index {
            continue;
        }
        if let Some(on_failure) = workflow.failure_rule(step)
            && let Some(target_idx) = workflow.step_index(&on_failure.go_to)
            && target_idx <= step_index
        {
            jumps = jumps.saturating_add(failure_cycles.get(&step.id).copied().unwrap_or(0));
        }
    }
    1u32.saturating_add(jumps)
}

/// Determines the index where post-brief execution starts.
///
/// Per Kern's guarantee, every Builder workflow begins with `agent: setter` and
/// `approval: brief`, which are satisfied once the brief is approved.
pub fn post_brief_start_index(workflow: &Workflow) -> usize {
    let mut start = 0;
    if let Some(first) = workflow.steps.first()
        && matches!(&first.kind, StepKind::Agent { agent_id } if agent_id == "setter")
    {
        start = 1;
        if let Some(second) = workflow.steps.get(1)
            && matches!(
                second.kind,
                StepKind::Approval {
                    approval: ApprovalKind::Brief,
                    ..
                }
            )
        {
            start = 2;
        }
    }
    start
}

/// Purely selects the next step to execute given the persisted step checkpoints
/// and failure cycle counts.
///
/// `agent_performance` is not an input. The workflow never reads it to choose a transition.
pub fn plan_next_step(
    workflow: &Workflow,
    steps_state: &[FeatureStepRecord],
    failure_cycles: &BTreeMap<String, u32>,
) -> PlannerDecision {
    let start_idx = post_brief_start_index(workflow);
    for (idx, step) in workflow.steps.iter().enumerate().skip(start_idx) {
        let req_cycle = required_cycle_for_step(workflow, failure_cycles, idx);
        let is_done = steps_state.iter().any(|rec| {
            rec.execution_key.is_empty()
                && rec.step_id == step.id
                && rec.cycle == req_cycle
                && matches!(rec.status, StepStatus::Done | StepStatus::Skipped)
        });
        if !is_done {
            return PlannerDecision::RunStep {
                step_index: idx,
                step_id: step.id.clone(),
                cycle: req_cycle,
            };
        }
    }
    PlannerDecision::Complete
}

/// What to do with one repository turn already stored for this step and cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoTurnDisposition {
    /// No confirmed result yet. A read-only `running` turn is retried with its prompt.
    Start,
    /// The turn output was committed and must not be sent to the provider again.
    Reuse,
    /// The provider failure was committed. Do not send the turn again.
    Failed,
    /// A write turn was interrupted. It runs again in a new session that is told
    /// the worktree may hold part of its work. `counted` is true for a crash.
    Recover { counted: bool },
}

/// Decides recovery for one repo turn from its durable status and permission.
pub fn repo_turn_disposition(status: Option<RepoTurnStatus>, write: bool) -> RepoTurnDisposition {
    match status {
        None | Some(RepoTurnStatus::Pending) => RepoTurnDisposition::Start,
        Some(RepoTurnStatus::Done) => RepoTurnDisposition::Reuse,
        Some(RepoTurnStatus::Failed) => RepoTurnDisposition::Failed,
        Some(RepoTurnStatus::Uncertain) => RepoTurnDisposition::Recover { counted: false },
        Some(RepoTurnStatus::Running) if write => RepoTurnDisposition::Recover { counted: true },
        Some(RepoTurnStatus::Running) => RepoTurnDisposition::Start,
    }
}

/// Purely evaluates a failure at `failing_step_index` against its `on_failure`
/// rule and current `failure_cycles` count (BEFORE incrementing).
///
/// Returns either `RunStep` (pointing to `go_to` in the incremented cycle) or
/// `Block` if no `on_failure` rule exists or `max_cycles` would be exceeded.
pub fn plan_after_failure(
    workflow: &Workflow,
    failing_step_index: usize,
    failure_cycles: &BTreeMap<String, u32>,
    findings: &[String],
) -> PlannerDecision {
    let Some(step) = workflow.steps.get(failing_step_index) else {
        return PlannerDecision::Block {
            step_id: "unknown".to_owned(),
            reason: "Índice de paso inválido".to_owned(),
        };
    };

    let Some(on_failure) = workflow.failure_rule(step) else {
        let detail = if findings.is_empty() {
            format!("El paso '{}' falló y no define regla on_failure.", step.id)
        } else {
            format!(
                "El paso '{}' falló sin regla on_failure: {}",
                step.id,
                findings.join("; ")
            )
        };
        return PlannerDecision::Block {
            step_id: step.id.clone(),
            reason: detail,
        };
    };

    let used_cycles = failure_cycles.get(&step.id).copied().unwrap_or(0);
    if used_cycles >= on_failure.max_cycles {
        let detail = if findings.is_empty() {
            format!(
                "El paso '{}' superó el máximo de {} ciclos de reintento.",
                step.id, on_failure.max_cycles
            )
        } else {
            format!(
                "El paso '{}' superó el máximo de {} ciclos de reintento. Últimos hallazgos: {}",
                step.id,
                on_failure.max_cycles,
                findings.join("; ")
            )
        };
        return PlannerDecision::Block {
            step_id: step.id.clone(),
            reason: detail,
        };
    }

    let Some(target_idx) = workflow.step_index(&on_failure.go_to) else {
        return PlannerDecision::Block {
            step_id: step.id.clone(),
            reason: format!(
                "El destino on_failure.go_to '{}' no existe en el workflow.",
                on_failure.go_to
            ),
        };
    };

    let mut next_cycles = failure_cycles.clone();
    next_cycles.insert(step.id.clone(), used_cycles + 1);
    let next_cycle = required_cycle_for_step(workflow, &next_cycles, target_idx);

    PlannerDecision::RunStep {
        step_index: target_idx,
        step_id: on_failure.go_to.clone(),
        cycle: next_cycle,
    }
}

/// Retry budget for one verification step, stored apart from the monotonic cycle.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BudgetState {
    pub same_count: u32,
    pub distinct_count: u32,
    pub last_fingerprint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetVerdict {
    Repair,
    Block,
}

/// Identity of one failure: repository, check and normalized error.
///
/// Digits and order do not change the fingerprint, so `error 1` and `error 2`
/// are the same failure and a reordered set does not look like progress.
pub fn failure_fingerprint(findings: &[String]) -> String {
    let mut parts: Vec<String> = findings
        .iter()
        .map(|finding| fingerprint_part(finding))
        .collect();
    parts.sort();
    parts.dedup();
    parts.join("\n")
}

fn fingerprint_part(finding: &str) -> String {
    let pieces: Vec<&str> = finding.splitn(3, '|').collect();
    if pieces.len() == 3 {
        format!(
            "{}|{}|{}",
            pieces[0].trim(),
            pieces[1].trim(),
            normalize_lines(pieces[2])
        )
    } else {
        format!("*|finding|{}", normalize_lines(finding))
    }
}

/// Parallel test runners print the same failures in a different order each run.
fn normalize_lines(text: &str) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .map(normalize_error)
        .filter(|line| !line.is_empty())
        .collect();
    lines.sort();
    lines.dedup();
    lines.join(" ")
}

pub fn normalize_error(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() {
                space = true;
            }
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

/// Compares `fingerprint` with the previous set for this step.
///
/// A repeated set uses `max_cycles`. A new set extends the cap to `max_cycles * 3`.
pub fn judge_budget(
    state: &BudgetState,
    fingerprint: &str,
    max_cycles: u32,
) -> (BudgetState, BudgetVerdict) {
    let mut next = state.clone();
    if !state.last_fingerprint.is_empty()
        && state.last_fingerprint == fingerprint
        && state.distinct_count > 0
    {
        next.same_count = state.same_count.saturating_add(1);
        let verdict = if next.same_count > max_cycles {
            BudgetVerdict::Block
        } else {
            BudgetVerdict::Repair
        };
        return (next, verdict);
    }
    next.distinct_count = state.distinct_count.saturating_add(1);
    next.same_count = 1;
    next.last_fingerprint = fingerprint.to_owned();
    let verdict = if next.distinct_count > max_cycles.saturating_mul(3) {
        BudgetVerdict::Block
    } else {
        BudgetVerdict::Repair
    };
    (next, verdict)
}

/// Same jump as [`plan_after_failure`] without the `max_cycles` cap.
///
/// Verification steps apply the cap through [`judge_budget`] so a new failure
/// can keep repairing past the base limit.
pub fn plan_failure_jump(
    workflow: &Workflow,
    failing_step_index: usize,
    failure_cycles: &BTreeMap<String, u32>,
) -> PlannerDecision {
    let Some(step) = workflow.steps.get(failing_step_index) else {
        return PlannerDecision::Block {
            step_id: "unknown".to_owned(),
            reason: "Índice de paso inválido".to_owned(),
        };
    };
    let Some(on_failure) = &step.on_failure else {
        return PlannerDecision::Block {
            step_id: step.id.clone(),
            reason: format!("El paso '{}' falló y no define regla on_failure.", step.id),
        };
    };
    let Some(target_idx) = workflow.step_index(&on_failure.go_to) else {
        return PlannerDecision::Block {
            step_id: step.id.clone(),
            reason: format!(
                "El destino on_failure.go_to '{}' no existe en el workflow.",
                on_failure.go_to
            ),
        };
    };
    let used_cycles = failure_cycles.get(&step.id).copied().unwrap_or(0);
    let mut next_cycles = failure_cycles.clone();
    next_cycles.insert(step.id.clone(), used_cycles.saturating_add(1));
    let next_cycle = required_cycle_for_step(workflow, &next_cycles, target_idx);
    PlannerDecision::RunStep {
        step_index: target_idx,
        step_id: on_failure.go_to.clone(),
        cycle: next_cycle,
    }
}

/// Revision of a delivery run key: `delivery:<revision>` for the first run and
/// `delivery:<revision>:<run>` for every later run of that revision.
pub fn delivery_revision_of(execution_key: &str) -> Option<u32> {
    let rest = execution_key.strip_prefix("delivery:")?;
    rest.split(':').next()?.parse().ok()
}

/// Key for the next run of a delivery revision, unique among the stored steps.
pub fn next_delivery_key(steps_state: &[FeatureStepRecord], revision: u32) -> String {
    let last_run = steps_state
        .iter()
        .filter(|rec| delivery_revision_of(&rec.execution_key) == Some(revision))
        .map(|rec| {
            rec.execution_key
                .split(':')
                .nth(2)
                .and_then(|run| run.parse::<u32>().ok())
                .unwrap_or(1)
        })
        .max();
    match last_run {
        None => format!("delivery:{revision}"),
        Some(run) => format!("delivery:{revision}:{}", run.saturating_add(1)),
    }
}

/// How many times each step failed inside one delivery revision. The revision has
/// its own limit and never touches `feature_step_cycles`.
pub fn delivery_failures(
    steps_state: &[FeatureStepRecord],
    revision: u32,
) -> BTreeMap<String, u32> {
    let mut failures = BTreeMap::new();
    for rec in steps_state {
        if rec.status == StepStatus::Failed
            && delivery_revision_of(&rec.execution_key) == Some(revision)
        {
            *failures.entry(rec.step_id.clone()).or_insert(0) += 1;
        }
    }
    failures
}

/// Newest record of each step across cycles, attempts and delivery runs, oldest
/// first. Every run inserts its own row, so the ULID gives the order.
pub fn newest_records(steps_state: &[FeatureStepRecord]) -> Vec<&FeatureStepRecord> {
    let mut newest: BTreeMap<&str, &FeatureStepRecord> = BTreeMap::new();
    for rec in steps_state {
        let entry = newest.entry(rec.step_id.as_str()).or_insert(rec);
        if rec.id > entry.id {
            *entry = rec;
        }
    }
    let mut records: Vec<_> = newest.into_values().collect();
    records.sort_by(|left, right| left.id.cmp(&right.id));
    records
}

/// One durable cursor for an escalation attempt or a delivery revision.
/// These runs reuse `visible_cycle` and never increment `feature_step_cycles`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionCursorView {
    pub execution_key: String,
    pub resume_step_index: usize,
    pub end_step_index: usize,
    pub visible_cycle: u32,
}

/// Whether an execution cursor may keep the approval given in the visible run.
/// Attempts and delivery revisions write new code, so an approval placed after a
/// write agent (always the case of `approval: delivery`) covers code the user has
/// not seen and must be asked again.
pub fn reuses_approval(
    workflow: &Workflow,
    steps_state: &[FeatureStepRecord],
    step_index: usize,
) -> bool {
    let Some(step) = workflow.steps.get(step_index) else {
        return false;
    };
    matches!(step.kind, StepKind::Approval { .. })
        && workflow.previous_write_step_id(step).is_none()
        && steps_state.iter().any(|rec| {
            rec.execution_key.is_empty()
                && rec.step_id == step.id
                && matches!(rec.status, StepStatus::Done | StepStatus::Skipped)
        })
}

/// Selects the next unfinished step inside an execution cursor.
/// A failed keyed step counts as finished so checks can hand off to review.
pub fn plan_execution_cursor(
    workflow: &Workflow,
    steps_state: &[FeatureStepRecord],
    cursor: &ExecutionCursorView,
) -> PlannerDecision {
    if workflow.steps.is_empty() || cursor.resume_step_index >= workflow.steps.len() {
        return PlannerDecision::CursorFinished;
    }
    let end = cursor
        .end_step_index
        .min(workflow.steps.len().saturating_sub(1));
    if cursor.resume_step_index > end {
        return PlannerDecision::CursorFinished;
    }
    for idx in cursor.resume_step_index..=end {
        let Some(step) = workflow.steps.get(idx) else {
            break;
        };
        let finished = steps_state.iter().any(|rec| {
            rec.step_id == step.id
                && rec.cycle == cursor.visible_cycle
                && rec.execution_key == cursor.execution_key
                && matches!(
                    rec.status,
                    StepStatus::Done | StepStatus::Skipped | StepStatus::Failed
                )
        }) || reuses_approval(workflow, steps_state, idx);
        if !finished {
            return PlannerDecision::RunStep {
                step_index: idx,
                step_id: step.id.clone(),
                cycle: cursor.visible_cycle,
            };
        }
    }
    PlannerDecision::CursorFinished
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::builtin_templates::TEMPLATE_HOTFIX_YAML;
    use crate::workflow_validate::parse_and_validate_workflow;

    fn done_rec(idx: usize, step_id: &str, cycle: u32) -> FeatureStepRecord {
        FeatureStepRecord {
            id: format!("{step_id}-{cycle}"),
            feature_id: "f1".to_owned(),
            step_index: i64::try_from(idx).unwrap(),
            step_id: step_id.to_owned(),
            cycle,
            execution_key: String::new(),
            status: StepStatus::Done,
            output_json: None,
            findings_json: None,
            started_at: None,
            finished_at: None,
        }
    }

    #[test]
    fn step_planner_advances_loops_on_failure_and_blocks_after_max_cycles() {
        let wf = parse_and_validate_workflow(TEMPLATE_HOTFIX_YAML, None).unwrap();
        // Hotfix steps: 0=setter, 1=brief_approval, 2=developer, 3=checks(max=2), 4=reviewer(max=2), 5=delivery, 6=commit, 7=pr
        let mut records = Vec::new();
        let mut cycles = BTreeMap::new();

        // Starts after setter + brief_approval -> developer cycle 1.
        assert_eq!(
            plan_next_step(&wf, &records, &cycles),
            PlannerDecision::RunStep {
                step_index: 2,
                step_id: "developer".to_owned(),
                cycle: 1,
            }
        );

        records.push(done_rec(2, "developer", 1));
        assert_eq!(
            plan_next_step(&wf, &records, &cycles),
            PlannerDecision::RunStep {
                step_index: 3,
                step_id: "checks".to_owned(),
                cycle: 1,
            }
        );

        // Failure 1 on checks -> jumps to developer cycle 2.
        assert_eq!(
            plan_after_failure(&wf, 3, &cycles, &["lint error".to_owned()]),
            PlannerDecision::RunStep {
                step_index: 2,
                step_id: "developer".to_owned(),
                cycle: 2,
            }
        );
        cycles.insert("checks".to_owned(), 1);
        assert_eq!(
            plan_next_step(&wf, &records, &cycles),
            PlannerDecision::RunStep {
                step_index: 2,
                step_id: "developer".to_owned(),
                cycle: 2,
            }
        );

        records.push(done_rec(2, "developer", 2));
        assert_eq!(
            plan_next_step(&wf, &records, &cycles),
            PlannerDecision::RunStep {
                step_index: 3,
                step_id: "checks".to_owned(),
                cycle: 2,
            }
        );

        // Failure 2 on checks -> jumps to developer cycle 3 (max_cycles = 2).
        assert_eq!(
            plan_after_failure(&wf, 3, &cycles, &["still failing".to_owned()]),
            PlannerDecision::RunStep {
                step_index: 2,
                step_id: "developer".to_owned(),
                cycle: 3,
            }
        );
        cycles.insert("checks".to_owned(), 2);

        // Failure 3 on checks -> exceeds max_cycles (2) -> Block!
        assert!(matches!(
            plan_after_failure(&wf, 3, &cycles, &["third failure".to_owned()]),
            PlannerDecision::Block { ref step_id, .. } if step_id == "checks"
        ));

        // If developer+checks succeed in cycle 3 and remaining steps succeed -> Complete!
        records.push(done_rec(2, "developer", 3));
        records.push(done_rec(3, "checks", 3));
        records.push(done_rec(4, "reviewer", 1));
        records.push(done_rec(5, "delivery_approval", 1));
        records.push(done_rec(6, "commit", 1));
        records.push(done_rec(7, "pull_request", 1));
        records.push(done_rec(8, "manual_verification", 1));
        assert_eq!(
            plan_next_step(&wf, &records, &cycles),
            PlannerDecision::Complete
        );
    }

    #[test]
    fn delivery_runs_get_unique_keys_and_count_failures_per_revision() {
        assert_eq!(next_delivery_key(&[], 2), "delivery:2");
        let rec = |id: &str, key: &str, status| FeatureStepRecord {
            id: id.to_owned(),
            execution_key: key.to_owned(),
            status,
            ..done_rec(3, "checks", 1)
        };
        let steps = vec![
            rec("01", "", StepStatus::Failed),
            rec("02", "delivery:2", StepStatus::Failed),
            rec("12", "delivery:2:10", StepStatus::Done),
            rec("11", "delivery:2:9", StepStatus::Failed),
            rec("03", "delivery:20", StepStatus::Failed),
        ];
        assert_eq!(next_delivery_key(&steps, 2), "delivery:2:11");
        assert_eq!(delivery_failures(&steps, 2).get("checks"), Some(&2));
        assert_eq!(newest_records(&steps)[0].id, "12");
        assert_eq!(delivery_revision_of("attempt:reviewer:1:focused"), None);
    }

    #[test]
    fn cursor_keeps_the_plan_approval_and_asks_for_delivery_again() {
        let template = crate::builtin_templates::find_builtin_template("completo").unwrap();
        let wf = parse_and_validate_workflow(&template.yaml, None).unwrap();
        let mut records: Vec<_> = wf
            .steps
            .iter()
            .enumerate()
            .map(|(idx, step)| done_rec(idx, &step.id, 1))
            .collect();
        let plan = wf.step_index("plan_approval").unwrap();
        let delivery = wf.step_index("delivery_approval").unwrap();
        assert!(reuses_approval(&wf, &records, plan));
        assert!(!reuses_approval(&wf, &records, delivery));

        // Also when the run resumes after the review that an attempt closed.
        let cursor = ExecutionCursorView {
            execution_key: "delivery:2:2".to_owned(),
            resume_step_index: delivery,
            end_step_index: wf.steps.len() - 1,
            visible_cycle: 1,
        };
        let next =
            |records: &[FeatureStepRecord]| match plan_execution_cursor(&wf, records, &cursor) {
                PlannerDecision::RunStep { step_id, .. } => step_id,
                other => panic!("unexpected decision {other:?}"),
            };
        assert_eq!(next(&records), "delivery_approval");
        records.push(FeatureStepRecord {
            execution_key: cursor.execution_key.clone(),
            ..done_rec(delivery, "delivery_approval", 1)
        });
        assert_eq!(next(&records), "commit");
    }

    #[test]
    fn repo_turn_disposition_reuses_done_retries_reads_and_recovers_interrupted_writes() {
        assert_eq!(
            repo_turn_disposition(None, true),
            RepoTurnDisposition::Start
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Pending), true),
            RepoTurnDisposition::Start
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Running), false),
            RepoTurnDisposition::Start
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Running), true),
            RepoTurnDisposition::Recover { counted: true }
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Uncertain), false),
            RepoTurnDisposition::Recover { counted: false }
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Done), true),
            RepoTurnDisposition::Reuse
        );
        assert_eq!(
            repo_turn_disposition(Some(RepoTurnStatus::Failed), false),
            RepoTurnDisposition::Failed
        );
    }

    #[test]
    fn budget_repairs_three_distinct_failures_and_blocks_a_repeat() {
        let mut state = BudgetState::default();
        for (finding, expected) in [
            ("api|lint|missing semicolon", BudgetVerdict::Repair),
            ("api|typecheck|wrong type", BudgetVerdict::Repair),
            ("api|build|link error", BudgetVerdict::Repair),
            ("api|docs|missing page", BudgetVerdict::Block),
        ] {
            let fingerprint = failure_fingerprint(&[finding.to_owned()]);
            let (next, verdict) = judge_budget(&state, &fingerprint, 1);
            assert_eq!(verdict, expected, "{finding}");
            state = next;
        }

        let repeated = BudgetState::default();
        let first = failure_fingerprint(&[
            "api|lint|error 12 at line 4".to_owned(),
            "web|build|link failed at item 3".to_owned(),
        ]);
        let same = failure_fingerprint(&[
            "web|build|link failed at item 9".to_owned(),
            "api|lint|error 4 at line 8".to_owned(),
        ]);
        assert_eq!(first, same);
        assert_eq!(
            failure_fingerprint(&["api|test|a failed in 3s\nb failed".to_owned()]),
            failure_fingerprint(&["api|test|b failed\na failed in 12s".to_owned()])
        );
        let (repeated, verdict) = judge_budget(&repeated, &first, 1);
        assert_eq!(verdict, BudgetVerdict::Repair);
        let (blocked, verdict) = judge_budget(&repeated, &same, 1);
        assert_eq!(verdict, BudgetVerdict::Block);
        assert_eq!(blocked.same_count, 2);
    }
}
