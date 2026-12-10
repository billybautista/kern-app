//! Tasks of a repository plan: validation, execution order, recovery decision
//! and the prompt of one task. Pure: no IO.

use std::collections::{BTreeSet, HashSet};

use sha2::{Digest, Sha256};
use store::RepoTurnStatus;

use crate::plan_schema::{PlanTask, RepoPlan, TechnicalPlan};
use crate::step_planner::RepoTurnDisposition;

/// Longest summary kept per finished task; later prompts carry it.
pub const SUMMARY_LIMIT: usize = 1500;

/// Rejects a repository plan whose tasks cannot run.
pub fn validate_repo_tasks(repo: &RepoPlan) -> Result<(), String> {
    let name = &repo.repo;
    let mut seen = HashSet::new();
    for task in &repo.tasks {
        if task.id.trim().is_empty() || task.title.trim().is_empty() {
            return Err(format!("cada task de '{name}' necesita un id y un título"));
        }
        if !seen.insert(task.id.as_str()) {
            return Err(format!(
                "el repositorio '{name}' repite el id de task '{}'",
                task.id
            ));
        }
    }
    for task in &repo.tasks {
        for dependency in &task.depends_on {
            if !seen.contains(dependency.as_str()) {
                return Err(format!(
                    "la task '{}' de '{name}' depende de '{dependency}', que no es una task de ese repositorio",
                    task.id
                ));
            }
        }
        if task
            .criteria
            .iter()
            .all(|criterion| criterion.trim().is_empty())
        {
            return Err(format!(
                "la task '{}' de '{name}' no cubre ningún criterio (AC-n)",
                task.id
            ));
        }
    }
    execution_order(&repo.tasks).map(|_| ()).map_err(|stuck| {
        format!(
            "las dependencias de las tasks de '{name}' son cíclicas: {}",
            stuck.join(", ")
        )
    })
}

/// Indexes of `tasks` with every task after its dependencies. Among tasks that
/// are ready, plan order wins, so the result is deterministic.
///
/// The error lists the ids that can never run.
pub fn execution_order(tasks: &[PlanTask]) -> Result<Vec<usize>, Vec<String>> {
    let mut placed: Vec<usize> = Vec::with_capacity(tasks.len());
    let mut done: HashSet<&str> = HashSet::new();
    while placed.len() < tasks.len() {
        let ready = tasks.iter().enumerate().find(|(index, task)| {
            !placed.contains(index)
                && task
                    .depends_on
                    .iter()
                    .all(|dependency| done.contains(dependency.as_str()))
        });
        let Some((index, task)) = ready else {
            return Err(tasks
                .iter()
                .enumerate()
                .filter(|(index, _)| !placed.contains(index))
                .map(|(_, task)| task.id.clone())
                .collect());
        };
        placed.push(index);
        done.insert(task.id.as_str());
    }
    Ok(placed)
}

/// Tasks in the order they run. A plan that failed validation yields plan order.
pub fn ordered_tasks(repo: &RepoPlan) -> Vec<&PlanTask> {
    match execution_order(&repo.tasks) {
        Ok(order) => order.into_iter().map(|index| &repo.tasks[index]).collect(),
        Err(_) => repo.tasks.iter().collect(),
    }
}

/// Every brief criterion needs a task. It can only be judged on the merged
/// plan, and only when every repository of the plan is split in tasks;
/// otherwise the work of a repository without tasks may cover it.
pub fn check_criteria_coverage(
    plan: &TechnicalPlan,
    brief_criteria: &[String],
) -> Result<(), String> {
    if plan.repos.is_empty() || plan.repos.iter().any(|repo| repo.tasks.is_empty()) {
        return Ok(());
    }
    let covered: BTreeSet<&str> = plan
        .repos
        .iter()
        .flat_map(|repo| &repo.tasks)
        .flat_map(|task| task.criteria.iter().map(String::as_str))
        .collect();
    let missing: Vec<&str> = brief_criteria
        .iter()
        .map(String::as_str)
        .filter(|criterion| !covered.contains(criterion))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "los criterios del brief {} no tienen ninguna task que los pruebe",
            missing.join(", ")
        ))
    }
}

/// Identifies the plan the tasks came from: a new plan restarts progress, the
/// same plan keeps it.
pub fn plan_key(step_id: &str, cycle: u32, repo: &RepoPlan) -> String {
    let tasks = serde_json::to_string(&repo.tasks).unwrap_or_default();
    let digest = Sha256::digest(format!("{step_id}\n{cycle}\n{tasks}"));
    hex::encode(&digest[..12])
}

/// What to do with the repository turn of a Developer that works by tasks.
///
/// A write turn left `running` between two tasks has no confirmed effect to
/// distrust: only a task that was `running` when kernd stopped is interrupted.
pub fn tasked_turn_disposition(
    status: Option<RepoTurnStatus>,
    task_in_flight: bool,
) -> RepoTurnDisposition {
    match status {
        Some(RepoTurnStatus::Running) if !task_in_flight => RepoTurnDisposition::Start,
        other => crate::step_planner::repo_turn_disposition(other, true),
    }
}

pub fn truncate_summary(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed.char_indices().nth(SUMMARY_LIMIT) {
        Some((end, _)) => format!("{}…", &trimmed[..end]),
        None => trimmed.to_owned(),
    }
}

pub struct DoneTask<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
}

pub struct TaskPrompt<'a> {
    pub feature_header: &'a str,
    pub repo_name: &'a str,
    pub repo_stack: &'a str,
    pub brief_json: &'a str,
    /// The repository plan without its tasks.
    pub repo_plan: Option<&'a str>,
    pub task: &'a PlanTask,
    pub done: &'a [DoneTask<'a>],
    pub commands: &'a str,
    /// The task was interrupted: its changes are already in the worktree.
    pub interrupted: bool,
}

pub fn build_task_prompt(input: &TaskPrompt<'_>) -> String {
    let task = input.task;
    let mut out = format!(
        "{}\n\n# Repository\n- Name: {}\n- Stack: {}\n\n# Approved Brief\n```json\n{}\n```\n",
        input.feature_header, input.repo_name, input.repo_stack, input.brief_json
    );
    if let Some(plan) = input.repo_plan {
        out.push_str("\n# Plan de este repositorio\n");
        out.push_str(plan);
        out.push('\n');
    }
    out.push_str(&format!(
        "\n# Tu task: `{}` — {} (tamaño: {})\n",
        task.id,
        task.title,
        task.size.as_str()
    ));
    for (label, items) in [
        ("Archivos", &task.files),
        ("Criterios que prueba", &task.criteria),
        ("Qué probar mientras trabajás", &task.tests),
        ("Depende de", &task.depends_on),
    ] {
        if !items.is_empty() {
            out.push_str(&format!("- {label}: {}\n", items.join(", ")));
        }
    }
    if !task.context.trim().is_empty() {
        out.push_str(&format!(
            "\n## Contexto del Arquitecto\n{}\n",
            task.context.trim()
        ));
    }
    if !input.done.is_empty() {
        out.push_str("\n# Tasks ya hechas en este repositorio\n");
        for done in input.done {
            out.push_str(&format!(
                "- `{}` — {}: {}\n",
                done.id,
                done.title,
                done.summary.trim()
            ));
        }
    }
    if input.interrupted {
        out.push('\n');
        out.push_str(crate::turn_recovery::INTERRUPTED_NOTICE);
        out.push('\n');
    }
    if !input.commands.is_empty() {
        out.push_str("\n# Checks de este repositorio\n");
        out.push_str(input.commands);
    }
    out.push_str(
        "\n# Cómo trabajar\nHacé solo esta task. Corré solo los tests de lo que tocaste y los tipos: \
         Kern corre la suite completa al final. Cerrá con un resumen corto de lo que hiciste.\n\
         \nDeliverable expected: `code`.",
    );
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::plan_schema::validate_plan_output;

    fn plan(tasks: serde_json::Value) -> Result<TechnicalPlan, String> {
        validate_plan_output(&json!({"repos": [{"repo": "api", "tasks": tasks}]}))
    }

    fn task(id: &str, depends: &[&str], criteria: &[&str]) -> serde_json::Value {
        json!({"id": id, "title": format!("Hacer {id}"), "dependsOn": depends, "criteria": criteria})
    }

    #[test]
    fn ac_1_a_valid_plan_with_tasks_parses_and_defaults_the_size() {
        let parsed = plan(json!([
            task("b", &["a"], &["AC-2"]),
            {"id": "a", "title": "Base", "size": "delicate", "files": ["src/a.rs"],
             "context": "usá X", "criteria": ["AC-1"], "tests": ["cargo test a"]}
        ]))
        .unwrap();
        let tasks = &parsed.repos[0].tasks;
        assert_eq!(tasks[0].size, crate::plan_schema::TaskSize::Normal);
        assert_eq!(tasks[1].size, crate::plan_schema::TaskSize::Delicate);
        assert_eq!(tasks[1].context, "usá X");
    }

    #[test]
    fn ac_1_a_task_with_zone_kind_and_risk_parses_and_older_plans_stay_valid() {
        let parsed = plan(json!([{
            "id": "a", "title": "Migrar", "zone": ["crates/store"], "kind": "migration",
            "risk": "high", "criteria": ["AC-1"]
        }]))
        .unwrap();
        let first = &parsed.repos[0].tasks[0];
        assert_eq!(first.zone, ["crates/store"]);
        assert_eq!(first.kind, Some(kern_core::TaskKind::Migration));
        assert_eq!(first.risk, Some(kern_core::TaskRisk::High));

        let old = plan(json!([task("b", &[], &["AC-1"])])).unwrap();
        let bare = &old.repos[0].tasks[0];
        assert!(bare.zone.is_empty() && bare.kind.is_none() && bare.risk.is_none());
        let stored = serde_json::to_string(&old.repos[0].tasks).unwrap();
        assert!(
            !stored.contains("zone") && !stored.contains("kind") && !stored.contains("risk"),
            "plans without the new data keep their stored shape"
        );
    }

    #[test]
    fn ac_1_an_unknown_kind_or_risk_is_rejected_with_a_clear_message() {
        let kind =
            plan(json!([{"id": "a", "title": "A", "kind": "frontned", "criteria": ["AC-1"]}]))
                .unwrap_err();
        assert!(
            kind.contains("'frontned'") && kind.contains("backend, frontend"),
            "{kind}"
        );
        let risk =
            plan(json!([{"id": "a", "title": "A", "risk": "extreme", "criteria": ["AC-1"]}]))
                .unwrap_err();
        assert!(
            risk.contains("'extreme'") && risk.contains("low, medium, high"),
            "{risk}"
        );
    }

    #[test]
    fn ac_1_a_plan_without_tasks_still_parses_and_keeps_its_old_shape() {
        let parsed = validate_plan_output(&json!({"repos": [{"repo": "api"}]})).unwrap();
        assert!(parsed.repos[0].tasks.is_empty());
        assert!(
            !serde_json::to_string(&parsed).unwrap().contains("tasks"),
            "stored plans without tasks stay as they were"
        );
    }

    #[test]
    fn ac_1_repeated_ids_missing_dependencies_and_cycles_are_rejected_clearly() {
        let repeated = plan(json!([
            task("a", &[], &["AC-1"]),
            task("a", &[], &["AC-1"])
        ]));
        assert!(repeated.unwrap_err().contains("repite el id de task 'a'"));

        let missing = plan(json!([task("a", &["zzz"], &["AC-1"])]));
        let message = missing.unwrap_err();
        assert!(
            message.contains("'zzz'") && message.contains("no es una task"),
            "{message}"
        );

        let cycle = plan(json!([
            task("a", &["b"], &["AC-1"]),
            task("b", &["a"], &["AC-1"]),
            task("c", &[], &["AC-1"])
        ]));
        let message = cycle.unwrap_err();
        assert!(
            message.contains("cíclicas") && message.contains("a, b"),
            "{message}"
        );
        assert!(!message.contains(", c"), "{message}");

        let itself = plan(json!([task("a", &["a"], &["AC-1"])]));
        assert!(itself.unwrap_err().contains("cíclicas"));
    }

    #[test]
    fn ac_1_a_task_without_criteria_is_rejected() {
        let message = plan(json!([task("a", &[], &[])])).unwrap_err();
        assert!(
            message.contains("'a'") && message.contains("ningún criterio"),
            "{message}"
        );
    }

    #[test]
    fn ac_1_a_brief_criterion_without_a_task_is_rejected_only_when_the_plan_uses_tasks() {
        let covered = plan(json!([task("a", &[], &["AC-1"])])).unwrap();
        let brief = vec!["AC-1".to_owned(), "AC-2".to_owned()];
        let message = check_criteria_coverage(&covered, &brief).unwrap_err();
        assert!(
            message.contains("AC-2") && !message.contains("AC-1,"),
            "{message}"
        );

        let both = plan(json!([
            task("a", &[], &["AC-1"]),
            task("b", &[], &["AC-2"])
        ]))
        .unwrap();
        assert!(check_criteria_coverage(&both, &brief).is_ok());

        let none = validate_plan_output(&json!({"repos": [{"repo": "api"}]})).unwrap();
        assert!(check_criteria_coverage(&none, &brief).is_ok());

        let mixed = validate_plan_output(&json!({"repos": [
            {"repo": "api", "tasks": [task("a", &[], &["AC-1"])]},
            {"repo": "web"}
        ]}))
        .unwrap();
        assert!(check_criteria_coverage(&mixed, &brief).is_ok());
    }

    #[test]
    fn ac_1_the_order_follows_dependencies_and_keeps_plan_order_among_ready_tasks() {
        let parsed = plan(json!([
            task("c", &["a"], &["AC-1"]),
            task("a", &[], &["AC-1"]),
            task("d", &[], &["AC-1"]),
            task("b", &["c", "d"], &["AC-1"])
        ]))
        .unwrap();
        let ids: Vec<&str> = ordered_tasks(&parsed.repos[0])
            .into_iter()
            .map(|task| task.id.as_str())
            .collect();
        // `c` is first in the plan but waits for `a`; `d` is ready before `c`.
        assert_eq!(ids, ["a", "c", "d", "b"]);
    }

    #[test]
    fn ac_3_a_running_turn_between_tasks_continues_and_with_a_task_in_flight_recovers() {
        use RepoTurnDisposition::*;
        assert_eq!(
            tasked_turn_disposition(Some(RepoTurnStatus::Running), false),
            Start
        );
        assert_eq!(
            tasked_turn_disposition(Some(RepoTurnStatus::Running), true),
            Recover { counted: true }
        );
        assert_eq!(
            tasked_turn_disposition(Some(RepoTurnStatus::Pending), true),
            Start
        );
        assert_eq!(
            tasked_turn_disposition(Some(RepoTurnStatus::Done), false),
            Reuse
        );
        assert_eq!(
            tasked_turn_disposition(Some(RepoTurnStatus::Uncertain), false),
            Recover { counted: false }
        );
    }

    #[test]
    fn ac_2_the_task_prompt_has_its_task_and_only_the_summaries_of_the_done_ones() {
        let parsed = plan(json!([
            {"id": "t2", "title": "Segunda", "context": "mirá foo()", "criteria": ["AC-2"],
             "files": ["src/b.rs"], "tests": ["cargo test b"], "dependsOn": ["t1"]},
            task("t1", &[], &["AC-1"])
        ]))
        .unwrap();
        let repo = &parsed.repos[0];
        let done = [DoneTask {
            id: "t1",
            title: "Primera",
            summary: "hice la base",
        }];
        let prompt = build_task_prompt(&TaskPrompt {
            feature_header: "# Feature F-1 — Título",
            repo_name: "api",
            repo_stack: "rust",
            brief_json: "{}",
            repo_plan: None,
            task: &repo.tasks[0],
            done: &done,
            commands: "- test: `cargo test`\n",
            interrupted: false,
        });
        assert!(prompt.contains("Título") && prompt.contains("`t2` — Segunda"));
        assert!(prompt.contains("mirá foo()") && prompt.contains("src/b.rs"));
        assert!(prompt.contains("`t1` — Primera: hice la base"));
        assert!(
            !prompt.contains("Hacer t1"),
            "other tasks are not in the prompt"
        );
        assert!(!prompt.contains("interrumpió"));
        let again = build_task_prompt(&TaskPrompt {
            interrupted: true,
            feature_header: "x",
            repo_name: "api",
            repo_stack: "rust",
            brief_json: "{}",
            repo_plan: None,
            task: &repo.tasks[0],
            done: &[],
            commands: "",
        });
        assert!(again.contains("git status") && again.contains("git diff"));
    }

    #[test]
    fn the_plan_key_changes_with_the_tasks_and_the_plan_cycle_only() {
        let a = plan(json!([task("a", &[], &["AC-1"])])).unwrap();
        let b = plan(json!([task("b", &[], &["AC-1"])])).unwrap();
        let key = |plan: &TechnicalPlan, cycle| plan_key("architect", cycle, &plan.repos[0]);
        assert_eq!(key(&a, 1), key(&a, 1));
        assert_ne!(key(&a, 1), key(&b, 1));
        assert_ne!(key(&a, 1), key(&a, 2));
    }
}
