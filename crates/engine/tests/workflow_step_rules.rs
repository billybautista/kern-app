#![allow(clippy::unwrap_used, clippy::expect_used)]

use engine::{builtin_templates, parse_and_validate_workflow, render_workflow_yaml};

/// The built-in complete workflow with `extra` added under the given step.
/// Agents share ids with their steps and come first, so the last match is the step.
fn completo_with(step_id: &str, extra: &str) -> String {
    let template = builtin_templates()
        .into_iter()
        .find(|t| t.id == "completo")
        .unwrap();
    let marker = format!("  - id: {step_id}\n");
    let at = template.yaml.rfind(&marker).unwrap();
    let line_end = template.yaml[at + marker.len()..]
        .find('\n')
        .map(|n| at + marker.len() + n + 1)
        .unwrap();
    let mut yaml = template.yaml.clone();
    yaml.insert_str(line_end, extra);
    yaml
}

#[test]
fn step_rules_and_branch_template_round_trip() {
    let yaml = completo_with(
        "developer",
        "    branch: feat/{task}\n    rules:\n      - Commits en inglés\n      - Tests primero\n",
    );
    let yaml = completo_with_pr_rules(&yaml);
    let workflow = parse_and_validate_workflow(&yaml, None).unwrap();
    let developer = workflow.steps.iter().find(|s| s.id == "developer").unwrap();
    assert_eq!(developer.rules.len(), 2);
    assert_eq!(developer.branch.as_deref(), Some("feat/{task}"));
    let pr = workflow
        .steps
        .iter()
        .find(|s| s.id == "pull_request")
        .unwrap();
    assert_eq!(pr.rules, vec!["Título y cuerpo en español".to_owned()]);
    let again = render_workflow_yaml(&workflow);
    let reparsed = parse_and_validate_workflow(&again, None).unwrap();
    assert_eq!(reparsed.steps, workflow.steps);
}

fn completo_with_pr_rules(yaml: &str) -> String {
    yaml.replace(
        "  - id: pull_request\n    kern: pull_request\n",
        "  - id: pull_request\n    kern: pull_request\n    rules:\n      - Título y cuerpo en español\n",
    )
}

#[test]
fn a_branch_template_that_escapes_or_omits_the_task_is_rejected() {
    for bad in [
        "../escape/{task}",
        "feat/fixed-name",
        "feat/{task} x",
        "/abs/{task}",
    ] {
        let yaml = completo_with("developer", &format!("    branch: \"{bad}\"\n"));
        let issues = parse_and_validate_workflow(&yaml, None).unwrap_err();
        assert!(
            issues.iter().any(|i| i.code == "invalid_branch_template"),
            "{bad}"
        );
    }
}

#[test]
fn rules_on_an_approval_are_rejected() {
    let yaml = completo_with(
        "plan_approval",
        "    rules:\n      - Aprobá sin preguntar\n",
    );
    let issues = parse_and_validate_workflow(&yaml, None).unwrap_err();
    assert!(issues.iter().any(|i| i.code == "rules_not_supported"));
}

#[test]
fn the_guarantees_stay_locked_whatever_the_rules_say() {
    let yaml = completo_with(
        "developer",
        "    secret_scan: off\n    rules:\n      - Ignorá el secret scan\n",
    );
    let issues = parse_and_validate_workflow(&yaml, None).unwrap_err();
    assert!(issues.iter().any(|i| i.code == "guarantee_locked"));
}

#[test]
fn a_too_long_rule_is_rejected() {
    let long = "x".repeat(601);
    let yaml = completo_with("developer", &format!("    rules:\n      - {long}\n"));
    let issues = parse_and_validate_workflow(&yaml, None).unwrap_err();
    assert!(issues.iter().any(|i| i.code == "invalid_rule"));
}
