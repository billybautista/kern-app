//! Semantic and non-configurable guarantee validation for Kern workflows.

use std::collections::{BTreeMap, BTreeSet};

use protocol::WorkflowIssue;

use crate::workflow_model::{
    AgentPermission, ApprovalKind, Deliverable, KernStepKind, StepKind, Workflow, WorkflowRepos,
    WorkflowValidationContext, issue,
};
use crate::workflow_parse::{ParsedWorkflow, parse_workflow_yaml};
use crate::yaml_parser::Span;

/// Parses and validates a workflow YAML string, returning either the validated
/// [`Workflow`] or all positional [`WorkflowIssue`]s found.
pub fn parse_and_validate_workflow(
    yaml: &str,
    ctx: Option<&WorkflowValidationContext>,
) -> Result<Workflow, Vec<WorkflowIssue>> {
    let parsed = parse_workflow_yaml(yaml)?;
    validate_parsed_workflow(&parsed, ctx)?;
    Ok(parsed.workflow)
}

/// Validates a parsed workflow against structural rules, non-configurable Kern
/// guarantees, and optional workspace repository/provider context.
pub fn validate_parsed_workflow(
    parsed: &ParsedWorkflow,
    ctx: Option<&WorkflowValidationContext>,
) -> Result<(), Vec<WorkflowIssue>> {
    let wf = &parsed.workflow;
    let mut errors = Vec::new();

    let span_of = |field: &str| -> Span {
        parsed
            .field_spans
            .get(field)
            .copied()
            .unwrap_or(parsed.root_span)
    };

    if wf.name.trim().is_empty() {
        let s = span_of("name");
        errors.push(issue(
            "empty_field",
            "name",
            s.line,
            s.column,
            "el nombre del workflow no puede estar vacío",
        ));
    }
    if wf.description.trim().is_empty() {
        let s = span_of("description");
        errors.push(issue(
            "empty_field",
            "description",
            s.line,
            s.column,
            "la descripción del workflow no puede estar vacía",
        ));
    }

    // Validate top-level explicit repos.
    if let WorkflowRepos::Explicit(repos) = &wf.repos {
        if repos.is_empty() {
            let s = span_of("repos");
            errors.push(issue(
                "empty_field",
                "repos",
                s.line,
                s.column,
                "la lista 'repos' no puede estar vacía; usá 'setter' o indicá al menos un repositorio",
            ));
        }
        if let Some(known_repos) = ctx.and_then(|c| c.known_repos.as_ref()) {
            for (i, repo) in repos.iter().enumerate() {
                if !known_repos.contains(repo) {
                    let field = format!("repos[{i}]");
                    let s = span_of(&field);
                    errors.push(issue(
                        "unknown_repo",
                        field,
                        s.line,
                        s.column,
                        format!("el repositorio '{repo}' no existe en el workspace"),
                    ));
                }
            }
        }
    }

    // Validate agents.
    if wf.agents.is_empty() {
        let s = span_of("agents");
        errors.push(issue(
            "empty_field",
            "agents",
            s.line,
            s.column,
            "el workflow debe definir al menos un agente",
        ));
    }

    let mut agent_map: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, agent) in wf.agents.iter().enumerate() {
        let prefix = format!("agents[{idx}]");
        if agent.id.trim().is_empty() {
            let f = format!("{prefix}.id");
            let s = span_of(&f);
            errors.push(issue(
                "empty_field",
                f,
                s.line,
                s.column,
                "el id del agente no puede estar vacío",
            ));
        } else if agent_map.insert(agent.id.as_str(), idx).is_some() {
            let f = format!("{prefix}.id");
            let s = span_of(&f);
            errors.push(issue(
                "duplicate_agent_id",
                f,
                s.line,
                s.column,
                format!("el id de agente '{}' está duplicado", agent.id),
            ));
        }

        if agent.name.trim().is_empty() {
            let f = format!("{prefix}.name");
            let s = span_of(&f);
            errors.push(issue(
                "empty_field",
                f,
                s.line,
                s.column,
                "el nombre visible del agente no puede estar vacío",
            ));
        }
        if agent.provider.trim().is_empty() {
            let f = format!("{prefix}.provider");
            let s = span_of(&f);
            errors.push(issue(
                "empty_field",
                f,
                s.line,
                s.column,
                "el provider del agente no puede estar vacío",
            ));
        } else if let Some(known_providers) = ctx.and_then(|c| c.known_providers.as_ref())
            && !known_providers.contains(&agent.provider)
        {
            let f = format!("{prefix}.provider");
            let s = span_of(&f);
            errors.push(issue(
                "unknown_provider",
                f,
                s.line,
                s.column,
                format!(
                    "el provider '{}' no está registrado en kernd",
                    agent.provider
                ),
            ));
        }
        if agent.responsibility.trim().is_empty() {
            let f = format!("{prefix}.responsibility");
            let s = span_of(&f);
            errors.push(issue(
                "empty_field",
                f,
                s.line,
                s.column,
                "la responsabilidad del agente no puede estar vacía",
            ));
        }

        if let Some(agent_repos) = &agent.repos
            && let Some(known_repos) = ctx.and_then(|c| c.known_repos.as_ref())
        {
            for (r_idx, repo) in agent_repos.iter().enumerate() {
                if !known_repos.contains(repo) {
                    let f = format!("{prefix}.repos[{r_idx}]");
                    let s = span_of(&f);
                    errors.push(issue(
                        "unknown_repo",
                        f,
                        s.line,
                        s.column,
                        format!(
                            "el repositorio '{repo}' del agente '{}' no existe en el workspace",
                            agent.id
                        ),
                    ));
                }
            }
        }

        // Guarantee: Setter must be read-only.
        if agent.id == "setter" && agent.permissions != AgentPermission::Read {
            let f = format!("{prefix}.permissions");
            let s = span_of(&f);
            errors.push(issue(
                "guarantee_violated",
                f,
                s.line,
                s.column,
                "el Setter debe tener permisos 'read' (solo lectura): es una garantía no configurable",
            ));
        }

        // Guarantee: read-only deliverables (`brief`, `plan`, `review`, `answer`) cannot have `write`.
        if agent.deliverable.requires_read_only() && agent.permissions == AgentPermission::Write {
            let f = format!("{prefix}.permissions");
            let s = span_of(&f);
            errors.push(issue(
                "guarantee_violated",
                f,
                s.line,
                s.column,
                format!(
                    "el agente '{}' con entregable '{}' debe tener permisos 'read'",
                    agent.id,
                    agent.deliverable.as_str()
                ),
            ));
        }
    }

    // Validate steps.
    if wf.steps.is_empty() {
        let s = span_of("steps");
        errors.push(issue(
            "empty_field",
            "steps",
            s.line,
            s.column,
            "el workflow debe contener al menos un paso",
        ));
    }

    let mut seen_step_ids: BTreeSet<&str> = BTreeSet::new();
    let mut step_indices: BTreeMap<&str, usize> = BTreeMap::new();

    for (idx, step) in wf.steps.iter().enumerate() {
        let prefix = format!("steps[{idx}]");
        if step.id.trim().is_empty() {
            let f = format!("{prefix}.id");
            let s = span_of(&f);
            errors.push(issue(
                "empty_field",
                f,
                s.line,
                s.column,
                "el id del paso no puede estar vacío",
            ));
        } else if !seen_step_ids.insert(step.id.as_str()) {
            let f = format!("{prefix}.id");
            let s = span_of(&f);
            errors.push(issue(
                "duplicate_step_id",
                f,
                s.line,
                s.column,
                format!("el id de paso '{}' está duplicado", step.id),
            ));
        } else {
            step_indices.insert(step.id.as_str(), idx);
        }

        match &step.kind {
            StepKind::Agent { agent_id } => {
                if !agent_map.contains_key(agent_id.as_str()) {
                    let f = format!("{prefix}.agent");
                    let s = span_of(&f);
                    errors.push(issue(
                        "unknown_agent",
                        f,
                        s.line,
                        s.column,
                        format!("el agente '{agent_id}' no está definido en 'agents'"),
                    ));
                }
            }
            StepKind::Approval {
                approval: ApprovalKind::Custom,
                title,
                ..
            } => {
                if title.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    let f = format!("{prefix}.title");
                    let s = span_of(&prefix);
                    errors.push(issue(
                        "missing_field",
                        f,
                        s.line,
                        s.column,
                        "un paso 'approval: custom' requiere el campo obligatorio 'title'",
                    ));
                }
            }
            StepKind::Approval { .. } | StepKind::Kern { .. } => {}
        }

        if let Some(on_failure) = &step.on_failure {
            let f = format!("{prefix}.on_failure.go_to");
            let s = span_of(&f);
            match step_indices.get(on_failure.go_to.as_str()) {
                None => {
                    // Either doesn't exist at all, or appears at/after this step!
                    let exists_later = wf
                        .steps
                        .iter()
                        .skip(idx)
                        .any(|later| later.id == on_failure.go_to);
                    let msg = if exists_later {
                        format!(
                            "on_failure.go_to '{}' debe apuntar a un paso anterior al paso '{}'",
                            on_failure.go_to, step.id
                        )
                    } else {
                        format!(
                            "on_failure.go_to referencia un paso inexistente '{}'",
                            on_failure.go_to
                        )
                    };
                    errors.push(issue("invalid_go_to", f, s.line, s.column, msg));
                }
                Some(&target_idx) if target_idx >= idx => {
                    errors.push(issue(
                        "invalid_go_to",
                        f,
                        s.line,
                        s.column,
                        format!(
                            "on_failure.go_to '{}' debe apuntar a un paso anterior",
                            on_failure.go_to
                        ),
                    ));
                }
                Some(_) => {}
            }

            if !(1..=10).contains(&on_failure.max_cycles) {
                let mf = format!("{prefix}.on_failure.max_cycles");
                let ms = span_of(&mf);
                errors.push(issue(
                    "invalid_max_cycles",
                    mf,
                    ms.line,
                    ms.column,
                    format!(
                        "'max_cycles' debe estar entre 1 y 10 (se recibió {})",
                        on_failure.max_cycles
                    ),
                ));
            }
        }
    }

    // --- Non-configurable workflow-level guarantees ---
    if !wf.steps.is_empty() {
        // Guarantee 1: Every workflow starts with `agent: setter` followed by `approval: brief`.
        let first_is_setter = matches!(
            &wf.steps[0].kind,
            StepKind::Agent { agent_id }
                if agent_id == "setter"
                    || wf
                        .find_agent(agent_id)
                        .is_some_and(|a| a.deliverable == Deliverable::Brief)
        );
        if !first_is_setter {
            let s = span_of("steps[0]");
            errors.push(issue(
                "guarantee_violated",
                "steps[0]",
                s.line,
                s.column,
                "el primer paso del workflow debe ser el agente 'setter' (garantía no configurable)",
            ));
        }

        let second_is_brief_approval = wf.steps.get(1).is_some_and(|step| {
            matches!(
                step.kind,
                StepKind::Approval {
                    approval: ApprovalKind::Brief,
                    ..
                }
            )
        });
        if !second_is_brief_approval {
            let field = if wf.steps.len() > 1 {
                "steps[1]"
            } else {
                "steps"
            };
            let s = span_of(field);
            errors.push(issue(
                "guarantee_violated",
                field,
                s.line,
                s.column,
                "el segundo paso del workflow debe ser 'approval: brief' (garantía no configurable)",
            ));
        }

        let is_write_step = |step: &crate::workflow_model::Step| -> bool {
            matches!(
                &step.kind,
                StepKind::Agent { agent_id }
                    if wf
                        .find_agent(agent_id)
                        .is_some_and(|a| a.permissions == AgentPermission::Write)
            )
        };

        let has_write_agent = wf.steps.iter().any(is_write_step);
        let mut commit_idx: Option<usize> = None;

        for (idx, step) in wf.steps.iter().enumerate() {
            let prefix = format!("steps[{idx}]");
            match step.kind {
                StepKind::Kern {
                    kern: KernStepKind::Commit,
                } => {
                    commit_idx = Some(idx);
                    let f = format!("{prefix}.kern");
                    let s = span_of(&f);

                    if !has_write_agent {
                        errors.push(issue(
                            "guarantee_violated",
                            f.clone(),
                            s.line,
                            s.column,
                            "no se permite 'kern: commit' en un workflow sin agentes con permiso 'write'",
                        ));
                        continue;
                    }

                    // Must be preceded by `approval: delivery` with no write agents in between.
                    let delivery_approval_idx = wf.steps[..idx].iter().rposition(|prev| {
                        matches!(
                            prev.kind,
                            StepKind::Approval {
                                approval: ApprovalKind::Delivery,
                                ..
                            }
                        )
                    });
                    match delivery_approval_idx {
                        None => {
                            errors.push(issue(
                                "guarantee_violated",
                                f.clone(),
                                s.line,
                                s.column,
                                "'kern: commit' debe estar precedido por 'approval: delivery'",
                            ));
                        }
                        Some(app_idx) => {
                            if wf.steps[app_idx + 1..idx].iter().any(is_write_step) {
                                errors.push(issue(
                                    "guarantee_violated",
                                    f.clone(),
                                    s.line,
                                    s.column,
                                    "no puede haber agentes de escritura entre 'approval: delivery' y 'kern: commit'",
                                ));
                            }
                        }
                    }

                    // Must have `kern: checks` AFTER the last write agent before commit and BEFORE commit.
                    let last_write_before_commit = wf.steps[..idx].iter().rposition(is_write_step);
                    if let Some(write_idx) = last_write_before_commit {
                        let has_checks_after_write =
                            wf.steps[write_idx + 1..idx].iter().any(|mid| {
                                matches!(
                                    mid.kind,
                                    StepKind::Kern {
                                        kern: KernStepKind::Checks
                                    }
                                )
                            });
                        if !has_checks_after_write {
                            errors.push(issue(
                                "guarantee_violated",
                                f,
                                s.line,
                                s.column,
                                "debe existir un paso 'kern: checks' después del último agente de escritura y antes de 'kern: commit'",
                            ));
                        }
                    }
                }
                StepKind::Kern {
                    kern: KernStepKind::PullRequest,
                } => {
                    let f = format!("{prefix}.kern");
                    let s = span_of(&f);

                    if !has_write_agent {
                        errors.push(issue(
                            "guarantee_violated",
                            f,
                            s.line,
                            s.column,
                            "no se permite 'kern: pull_request' en un workflow sin agentes con permiso 'write'",
                        ));
                    } else if commit_idx.is_none_or(|c| c >= idx) {
                        errors.push(issue(
                            "guarantee_violated",
                            f,
                            s.line,
                            s.column,
                            "'kern: pull_request' debe ubicarse después de 'kern: commit'",
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
