#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use engine::{WorkflowValidationContext, builtin_templates, parse_and_validate_workflow};

fn fixture_yaml(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("workflows")
        .join(name);
    std::fs::read_to_string(&path).unwrap()
}

#[test]
fn workflow_all_five_builtin_templates_validate() {
    let templates = builtin_templates();
    assert_eq!(templates.len(), 5);
    let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "completo",
            "solo-back",
            "solo-front",
            "hotfix",
            "investigar"
        ]
    );
    for tpl in templates {
        let wf = parse_and_validate_workflow(&tpl.yaml, None)
            .unwrap_or_else(|errs| panic!("template '{}' failed validation: {errs:?}", tpl.id));
        assert!(!wf.name.is_empty());
        assert!(!wf.steps.is_empty());
    }
}

#[test]
fn workflow_valid_custom_fixture_and_workspace_context_check() {
    let yaml = fixture_yaml("valid_custom.yaml");
    let wf = parse_and_validate_workflow(&yaml, None).unwrap();
    assert_eq!(wf.name, "Custom Valid");
    assert_eq!(wf.steps.len(), 8);

    // Context with matching repos and provider passes.
    let ok_ctx = WorkflowValidationContext {
        known_repos: Some(BTreeSet::from(["api".to_owned(), "web".to_owned()])),
        known_providers: Some(BTreeSet::from(["fake".to_owned()])),
    };
    assert!(parse_and_validate_workflow(&yaml, Some(&ok_ctx)).is_ok());

    // Context missing repo `web` and provider `fake` reports both issues with line numbers.
    let bad_ctx = WorkflowValidationContext {
        known_repos: Some(BTreeSet::from(["api".to_owned()])),
        known_providers: Some(BTreeSet::from(["claude".to_owned()])),
    };
    let errs = parse_and_validate_workflow(&yaml, Some(&bad_ctx)).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.code == "unknown_repo" && e.field == "repos[1]" && e.line == 3)
    );
    assert!(
        errs.iter()
            .any(|e| e.code == "unknown_provider" && e.field == "agents[0].provider")
    );
}

#[test]
fn workflow_reports_exact_line_and_field_for_invalid_step_kern_and_unknown_field() {
    let yaml = fixture_yaml("invalid_step_kern.yaml");
    let errs = parse_and_validate_workflow(&yaml, None).unwrap_err();
    let kern_err = errs
        .iter()
        .find(|e| e.field == "steps[3].kern")
        .expect("expected error on steps[3].kern");
    assert_eq!(kern_err.code, "invalid_value");
    assert_eq!(kern_err.line, 23, "unexpected line: {kern_err:?}");

    let unknown_field_yaml = "\
name: Unknown Field
description: Has bogus field
repos: setter
mystery_key: 123
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Read
    deliverable: brief
steps:
  - agent: setter
  - approval: brief
";
    let errs2 = parse_and_validate_workflow(unknown_field_yaml, None).unwrap_err();
    let unk = errs2
        .iter()
        .find(|e| e.code == "unknown_field")
        .expect("expected unknown_field");
    assert_eq!(unk.field, "mystery_key");
    assert_eq!(unk.line, 4);
}

#[test]
fn workflow_rejects_broken_references_go_to_forward_and_max_cycles_out_of_range() {
    let yaml = "\
name: Broken Refs
description: Invalid go_to, unknown agent, max_cycles out of range.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Read
    deliverable: brief
  - id: dev
    name: Dev
    provider: fake
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief
    approval: brief
  - id: dev
    agent: ghost_agent
    on_failure:
      go_to: later_step
      max_cycles: 99
  - id: later_step
    kern: checks
    on_failure:
      go_to: nonexistent_step
      max_cycles: 2
";
    let errs = parse_and_validate_workflow(yaml, None).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.code == "invalid_max_cycles" && e.field == "steps[2].on_failure.max_cycles"),
        "errs: {errs:?}"
    );

    // Separate check where max_cycles is valid so on_failure parses and go_to is checked.
    let yaml2 = yaml.replace("max_cycles: 99", "max_cycles: 3");
    let errs2 = parse_and_validate_workflow(&yaml2, None).unwrap_err();
    assert!(
        errs2
            .iter()
            .any(|e| e.code == "unknown_agent" && e.field == "steps[2].agent"),
        "errs2: {errs2:?}"
    );
    assert!(
        errs2
            .iter()
            .any(|e| e.code == "invalid_go_to" && e.field == "steps[2].on_failure.go_to"),
        "errs2: {errs2:?}"
    );
    assert!(
        errs2
            .iter()
            .any(|e| e.code == "invalid_go_to" && e.field == "steps[3].on_failure.go_to"),
        "errs2: {errs2:?}"
    );
}

#[test]
fn workflow_rejects_attempts_to_disable_or_violate_non_configurable_guarantees() {
    // 1. Locked key `worktree: false` -> guarantee_locked at exact line.
    let locked = fixture_yaml("invalid_locked_guarantee.yaml");
    let errs = parse_and_validate_workflow(&locked, None).unwrap_err();
    let lock_err = errs
        .iter()
        .find(|e| e.code == "guarantee_locked")
        .expect("expected guarantee_locked");
    assert_eq!(lock_err.field, "worktree");
    assert_eq!(lock_err.line, 3);

    // 2. Setter with write permissions -> guarantee_violated.
    let setter_write = "\
name: Setter Write
description: Bad setter
repos: setter
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: write
    responsibility: Read
    deliverable: brief
steps:
  - agent: setter
  - approval: brief
";
    let errs2 = parse_and_validate_workflow(setter_write, None).unwrap_err();
    assert!(
        errs2
            .iter()
            .any(|e| e.code == "guarantee_violated" && e.field == "agents[0].permissions"),
        "errs2: {errs2:?}"
    );

    // 3. Commit without `approval: delivery` and without `kern: checks` after write agent.
    let no_delivery_or_checks = "\
name: Skip Checks And Delivery
description: Bad delivery
repos: setter
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Read
    deliverable: brief
  - id: dev
    name: Dev
    provider: fake
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - agent: setter
  - approval: brief
  - agent: dev
  - kern: commit
  - kern: pull_request
";
    let errs3 = parse_and_validate_workflow(no_delivery_or_checks, None).unwrap_err();
    let commit_violations: Vec<_> = errs3
        .iter()
        .filter(|e| e.code == "guarantee_violated" && e.field == "steps[3].kern")
        .collect();
    assert_eq!(
        commit_violations.len(),
        2,
        "expected both missing delivery approval and missing checks violations: {errs3:?}"
    );
}

#[test]
fn workflow_docs_example_extracts_and_validates_cleanly() {
    let doc_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("workflows.md");
    let content = std::fs::read_to_string(&doc_path).expect("docs/workflows.md must exist");
    let start_marker = "<!-- kern:workflow-example:start -->";
    let end_marker = "<!-- kern:workflow-example:end -->";
    let start = content
        .find(start_marker)
        .expect("missing start marker in docs/workflows.md")
        + start_marker.len();
    let end = content
        .find(end_marker)
        .expect("missing end marker in docs/workflows.md");
    let section = &content[start..end];
    let fence_start = section.find("```yaml").expect("missing ```yaml fence") + "```yaml".len();
    let fence_end = section[fence_start..]
        .find("```")
        .expect("missing closing fence");
    let yaml = section[fence_start..fence_start + fence_end].trim();

    let wf = parse_and_validate_workflow(yaml, None)
        .unwrap_or_else(|errs| panic!("docs/workflows.md example failed validation: {errs:?}"));
    assert_eq!(wf.name, "Feature estándar");
    assert_eq!(wf.steps.len(), 8);
}
