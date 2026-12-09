//! Renders a validated [`Workflow`] back to the YAML dialect this crate parses.

use crate::workflow_model::{AgentPermission, KernStepKind, StepKind, Workflow, WorkflowRepos};

pub fn render_workflow_yaml(workflow: &Workflow) -> String {
    let mut out = String::new();
    out.push_str(&format!("name: {}\n", scalar(&workflow.name)));
    out.push_str(&format!("description: {}\n", scalar(&workflow.description)));
    match &workflow.repos {
        WorkflowRepos::Setter => out.push_str("repos: setter\n"),
        WorkflowRepos::Explicit(names) => {
            out.push_str("repos:\n");
            for name in names {
                out.push_str(&format!("  - {}\n", scalar(name)));
            }
        }
    }
    out.push_str("\nagents:\n");
    for agent in &workflow.agents {
        out.push_str(&format!("  - id: {}\n", scalar(&agent.id)));
        out.push_str(&format!("    name: {}\n", scalar(&agent.name)));
        out.push_str(&format!("    provider: {}\n", scalar(&agent.provider)));
        if let Some(model) = &agent.model {
            out.push_str(&format!("    model: {}\n", scalar(model)));
        }
        if let Some(models) = agent.models.as_ref().filter(|models| !models.is_empty()) {
            out.push_str("    models:\n");
            for (size, entry) in [
                ("small", &models.small),
                ("normal", &models.normal),
                ("delicate", &models.delicate),
            ] {
                let Some(entry) = entry else { continue };
                out.push_str(&format!("      {size}:\n"));
                out.push_str(&format!("        provider: {}\n", scalar(&entry.provider)));
                if let Some(model) = &entry.model {
                    out.push_str(&format!("        model: {}\n", scalar(model)));
                }
            }
        }
        let permission = match agent.permissions {
            AgentPermission::Read => "read",
            AgentPermission::Write => "write",
        };
        out.push_str(&format!("    permissions: {permission}\n"));
        if let Some(repos) = &agent.repos {
            out.push_str("    repos:\n");
            for repo in repos {
                out.push_str(&format!("      - {}\n", scalar(repo)));
            }
        }
        out.push_str(&format!(
            "    responsibility: {}\n",
            scalar(&agent.responsibility)
        ));
        if !agent.rules.is_empty() {
            out.push_str("    rules:\n");
            for rule in &agent.rules {
                out.push_str(&format!("      - {}\n", scalar(rule)));
            }
        }
        out.push_str(&format!(
            "    deliverable: {}\n",
            agent.deliverable.as_str()
        ));
    }
    out.push_str("\nsteps:\n");
    for step in &workflow.steps {
        out.push_str(&format!("  - id: {}\n", scalar(&step.id)));
        match &step.kind {
            StepKind::Agent { agent_id } => {
                out.push_str(&format!("    agent: {}\n", scalar(agent_id)));
            }
            StepKind::Approval {
                approval,
                title,
                instructions,
            } => {
                out.push_str(&format!("    approval: {}\n", approval.as_str()));
                if let Some(title) = title {
                    out.push_str(&format!("    title: {}\n", scalar(title)));
                }
                if let Some(instructions) = instructions {
                    out.push_str(&format!("    instructions: {}\n", scalar(instructions)));
                }
            }
            StepKind::Kern { kern } => {
                out.push_str(&format!("    kern: {}\n", kern_name(*kern)));
            }
        }
        if let Some(branch) = &step.branch {
            out.push_str(&format!("    branch: {}\n", scalar(branch)));
        }
        if !step.rules.is_empty() {
            out.push_str("    rules:\n");
            for rule in &step.rules {
                out.push_str(&format!("      - {}\n", scalar(rule)));
            }
        }
        if let Some(on_failure) = &step.on_failure {
            out.push_str("    on_failure:\n");
            out.push_str(&format!("      go_to: {}\n", scalar(&on_failure.go_to)));
            out.push_str(&format!("      max_cycles: {}\n", on_failure.max_cycles));
            if let Some(agent) = &on_failure.escalate_to {
                out.push_str(&format!("      escalate_to: {}\n", scalar(agent)));
            }
        }
        if step.fixes.is_some() {
            out.push_str("    fixes: small\n");
        }
        if let Some(severities) = &step.blocking_severities {
            out.push_str("    blocking_severities:\n");
            for severity in severities {
                out.push_str(&format!("      - {}\n", severity.as_str()));
            }
        }
    }
    out
}

fn kern_name(kind: KernStepKind) -> &'static str {
    match kind {
        KernStepKind::Checks => "checks",
        KernStepKind::FunctionalTests => "functional_tests",
        KernStepKind::BrowserTests => "browser_tests",
        KernStepKind::Commit => "commit",
        KernStepKind::PullRequest => "pull_request",
        KernStepKind::ManualVerification => "manual_verification",
    }
}

fn scalar(value: &str) -> String {
    let simple = !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.');
    if simple {
        value.to_owned()
    } else {
        let mut quoted = String::from("\"");
        for ch in value.chars() {
            match ch {
                '\\' => quoted.push_str("\\\\"),
                '"' => quoted.push_str("\\\""),
                '\n' => quoted.push_str("\\n"),
                _ => quoted.push(ch),
            }
        }
        quoted.push('"');
        quoted
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::workflow_model::FindingSeverity;

    #[test]
    fn every_step_field_survives_the_round_trip() {
        let template = crate::builtin_templates::find_builtin_template("completo").unwrap();
        let mut workflow = crate::parse_and_validate_workflow(&template.yaml, None).unwrap();
        let review = workflow
            .steps
            .iter()
            .position(|step| workflow.is_review_step(step))
            .unwrap();
        let rescue = workflow.agents[0].id.clone();
        let mut rule = workflow.failure_rule(&workflow.steps[review]).unwrap();
        rule.escalate_to = Some(rescue);
        workflow.steps[review].on_failure = Some(rule);
        workflow.steps[review].blocking_severities = Some(vec![FindingSeverity::Critical]);

        let parsed =
            crate::workflow_parse::parse_workflow_yaml(&render_workflow_yaml(&workflow)).unwrap();
        assert_eq!(parsed.workflow.steps, workflow.steps);
    }

    const WITH_MODELS: &str = "\
name: Modelos
description: Un modelo por tamaño.
repos: setter
agents:
  - id: developer
    name: developer
    provider: claude
    model: sonnet
    models:
      small:
        provider: codex
        model: mini
      delicate:
        provider: claude
    permissions: write
    responsibility: Code
    deliverable: code
steps:
  - id: developer
    agent: developer
";

    #[test]
    fn ac_1_models_per_size_survive_the_yaml_round_trip() {
        let workflow = crate::workflow_parse::parse_workflow_yaml(WITH_MODELS)
            .unwrap()
            .workflow;
        let rendered = render_workflow_yaml(&workflow);
        let again = crate::workflow_parse::parse_workflow_yaml(&rendered)
            .unwrap()
            .workflow;
        assert_eq!(again, workflow);
        let models = again.agents[0].models.as_ref().unwrap();
        assert_eq!(
            models.small.as_ref().unwrap().model.as_deref(),
            Some("mini")
        );
        assert!(models.normal.is_none());
        assert_eq!(models.delicate.as_ref().unwrap().provider, "claude");
        // The stored model of the workflow keeps them too.
        let stored: crate::workflow_model::Workflow =
            serde_json::from_str(&serde_json::to_string(&workflow).unwrap()).unwrap();
        assert_eq!(stored, workflow);
    }

    #[test]
    fn ac_1_workflows_without_models_render_and_store_exactly_as_before() {
        // The quick template is the one that picks a model per task size.
        for template in crate::builtin_templates()
            .into_iter()
            .filter(|template| template.id != "rapido")
        {
            let workflow = crate::parse_and_validate_workflow(&template.yaml, None).unwrap();
            assert!(workflow.agents.iter().all(|agent| agent.models.is_none()));
            assert!(!render_workflow_yaml(&workflow).contains("models"));
            assert!(!serde_json::to_string(&workflow).unwrap().contains("models"));
        }
    }
}
