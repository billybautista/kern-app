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
fn workflow_all_builtin_templates_validate() {
    let templates = builtin_templates();
    let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["completo"]);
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
    assert_eq!(wf.steps.len(), 7);

    // Context with matching repos and provider passes.
    let ok_ctx = WorkflowValidationContext {
        known_repos: Some(BTreeSet::from(["api".to_owned(), "web".to_owned()])),
        known_providers: Some(BTreeSet::from(["fake".to_owned()])),
        resolved_repos: None,
    };
    assert!(parse_and_validate_workflow(&yaml, Some(&ok_ctx)).is_ok());

    // Context missing repo `web` and provider `fake` reports both issues with line numbers.
    let bad_ctx = WorkflowValidationContext {
        known_repos: Some(BTreeSet::from(["api".to_owned()])),
        known_providers: Some(BTreeSet::from(["claude".to_owned()])),
        resolved_repos: None,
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
    agent: dev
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

    // 3. Commit without `approval: delivery`.
    let no_delivery = "\
name: Skip Delivery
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
    let errs3 = parse_and_validate_workflow(no_delivery, None).unwrap_err();
    let commit_violations: Vec<_> = errs3
        .iter()
        .filter(|e| e.code == "guarantee_violated" && e.field == "steps[3].kern")
        .collect();
    assert_eq!(
        commit_violations.len(),
        1,
        "expected the missing delivery approval violation: {errs3:?}"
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
    assert_eq!(wf.steps.len(), 5);
}

fn review_yaml(repos_block: &str, escalate_to: &str, extra_agent: &str) -> String {
    format!(
        r#"name: Review escalate
description: Validates escalate_to.
{repos_block}
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Write the brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Write the change.
    deliverable: code
  - id: reviewer
    name: Reviewer
    provider: fake
    permissions: read
    responsibility: Review the diff.
    deliverable: review
{extra_agent}steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: reviewer
    agent: reviewer
    blocking_severities: [CRITICAL, HIGH, MEDIUM]
    on_failure:
      go_to: developer
      max_cycles: 2
      escalate_to: {escalate_to}
"#
    )
}

#[test]
fn escalate_to_read_only_original_or_without_repo_reports_line_and_field() {
    let explicit = "repos:\n  - api";

    let yaml_ro = review_yaml(explicit, "reviewer", "");
    let expected_line = yaml_ro
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("escalate_to:"))
        .map(|(idx, _)| u32::try_from(idx + 1).unwrap())
        .unwrap();
    let read_only = parse_and_validate_workflow(&yaml_ro, None).unwrap_err();
    let issue = read_only
        .iter()
        .find(|issue| issue.code == "invalid_escalate_to")
        .unwrap_or_else(|| panic!("expected invalid_escalate_to, got: {read_only:?}"));
    assert_eq!(issue.field, "steps[3].on_failure.escalate_to");
    assert_eq!(issue.line, expected_line);

    let original =
        parse_and_validate_workflow(&review_yaml(explicit, "developer", ""), None).unwrap_err();
    assert!(original.iter().any(|issue| {
        issue.code == "invalid_escalate_to"
            && issue.field == "steps[3].on_failure.escalate_to"
            && issue.line == expected_line
    }));

    let other = r#"  - id: other
    name: Other
    provider: fake
    permissions: write
    repos: [web]
    responsibility: Writes another repo.
    deliverable: code
"#;
    let missing =
        parse_and_validate_workflow(&review_yaml(explicit, "other", other), None).unwrap_err();
    assert!(
        missing.iter().any(|issue| {
            issue.code == "invalid_escalate_to" && issue.field == "steps[3].on_failure.escalate_to"
        }),
        "expected invalid_escalate_to for missing repo, got: {missing:?}"
    );

    // When `repos: setter`, `other` (scoped to `web`) passes initial validation but fails
    // once the Setter resolves `api` as the effective repository scope.
    let setter_yaml = review_yaml("repos: setter", "other", other);
    assert!(parse_and_validate_workflow(&setter_yaml, None).is_ok());
    let resolved_ctx = WorkflowValidationContext {
        known_repos: None,
        known_providers: None,
        resolved_repos: Some(BTreeSet::from(["api".to_owned()])),
    };
    let resolved_err = parse_and_validate_workflow(&setter_yaml, Some(&resolved_ctx)).unwrap_err();
    assert!(
        resolved_err.iter().any(|issue| {
            issue.code == "invalid_escalate_to" && issue.field == "steps[3].on_failure.escalate_to"
        }),
        "expected invalid_escalate_to for resolved_repos, got: {resolved_err:?}"
    );

    let eligible = r#"  - id: other
    name: Other
    provider: other
    permissions: write
    repos: [api]
    responsibility: Rescue writer.
    deliverable: code
"#;
    let ok = parse_and_validate_workflow(&review_yaml(explicit, "other", eligible), None).unwrap();
    assert_eq!(
        ok.steps[3]
            .on_failure
            .as_ref()
            .unwrap()
            .escalate_to
            .as_deref(),
        Some("other")
    );
    assert_eq!(ok.steps[3].effective_blocking_severities().len(), 3);

    let bad_step = "\
name: Bad severities
description: blocking_severities only on review.
repos: [api]
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Write.
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
    blocking_severities: [HIGH]
";
    let errs = parse_and_validate_workflow(bad_step, None).unwrap_err();
    assert!(
        errs.iter()
            .any(|issue| issue.code == "invalid_value"
                && issue.field.contains("blocking_severities"))
    );
}

#[test]
fn review_repair_target_must_be_a_developer_covering_the_review_scope() {
    let yaml = review_yaml("repos: [api, web]", "rescue", "").replace(
        "  - id: reviewer\n    agent: reviewer",
        "  - id: inspect\n    agent: reviewer\n  - id: approve\n    approval: custom\n    title: Mirar\n  - id: reviewer\n    agent: reviewer",
    ).replace("      escalate_to: rescue\n", "");
    for target in ["inspect", "approve", "brief_approval"] {
        let invalid = yaml.replace("go_to: developer", &format!("go_to: {target}"));
        let issues = parse_and_validate_workflow(&invalid, None).unwrap_err();
        let issue = issues
            .iter()
            .find(|issue| {
                issue.code == "invalid_review_repair" && issue.field == "steps[5].on_failure.go_to"
            })
            .unwrap();
        assert_eq!(
            invalid
                .lines()
                .nth(usize::try_from(issue.line - 1).unwrap())
                .unwrap()
                .trim(),
            format!("go_to: {target}")
        );
    }
    let scoped = yaml.replace(
        "    responsibility: Write the change.",
        "    repos: [api]\n    responsibility: Write the change.",
    );
    assert!(
        parse_and_validate_workflow(&scoped, None)
            .unwrap_err()
            .iter()
            .any(|issue| issue.code == "invalid_review_repair")
    );
}

#[test]
fn a_stored_workflow_loses_its_setter_steps_and_keeps_the_rest() {
    let yaml = "\
name: Old
description: Saved before the Setter left.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: fake
    permissions: read
    responsibility: Brief.
    deliverable: brief
  - id: developer
    name: Developer
    provider: fake
    permissions: write
    responsibility: Write.
    deliverable: code
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: developer
    agent: developer
  - id: delivery_approval
    approval: delivery
";
    let mut workflow = parse_and_validate_workflow(yaml, None).unwrap();
    assert!(workflow.drop_setter_steps());
    let steps: Vec<&str> = workflow.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(steps, ["developer", "delivery_approval"]);
    let agents: Vec<&str> = workflow.agents.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(agents, ["developer"]);
    assert!(
        !workflow.drop_setter_steps(),
        "a second pass changes nothing"
    );
}
