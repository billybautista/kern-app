//! Positional YAML -> raw workflow model parser with line/column retention
//! and immediate rejection of locked guarantee keys and unknown fields.

use std::collections::BTreeMap;

use protocol::WorkflowIssue;

use crate::workflow_model::{
    AgentDef, AgentModels, AgentPermission, ApprovalKind, Deliverable, FindingSeverity,
    KernStepKind, OnFailure, ReviewFixes, SizeModel, Step, StepKind, Workflow, WorkflowRepos,
    issue,
};
use crate::yaml_parser::{MarkedYaml, Span, YamlScalar, YamlValue, parse_yaml};

/// Keys that attempt to toggle or override non-configurable Kern guarantees.
pub const LOCKED_GUARANTEE_KEYS: [&str; 10] = [
    "worktree",
    "worktrees",
    "isolation",
    "secret_scan",
    "skip_secret_scan",
    "skip_checks",
    "force_push",
    "guarantees",
    "no_worktree",
    "bypass_guarantees",
];

/// Parsed workflow alongside source spans for every semantic check.
#[derive(Debug, Clone)]
pub struct ParsedWorkflow {
    pub workflow: Workflow,
    pub root_span: Span,
    pub field_spans: BTreeMap<String, Span>,
    pub explicit_step_ids: Vec<bool>,
}

/// Parses YAML into a [`ParsedWorkflow`], collecting all structural and type errors
/// with exact 1-based line, column and field path.
pub fn parse_workflow_yaml(yaml: &str) -> Result<ParsedWorkflow, Vec<WorkflowIssue>> {
    let root = match parse_yaml(yaml) {
        Ok(node) => node,
        Err(err) => {
            return Err(vec![issue(
                "yaml_syntax",
                "",
                err.span.line,
                err.span.column,
                err.message,
            )]);
        }
    };

    let mut errors = Vec::new();
    let mut spans = BTreeMap::new();

    let Some(entries) = root.as_mapping() else {
        return Err(vec![issue(
            "invalid_type",
            "",
            root.span.line,
            root.span.column,
            format!(
                "el documento de workflow debe ser un objeto YAML, se recibió {}",
                root.type_label()
            ),
        )]);
    };

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut repos: Option<WorkflowRepos> = None;
    let mut agents: Vec<AgentDef> = Vec::new();
    let mut steps: Vec<Step> = Vec::new();
    let mut explicit_step_ids: Vec<bool> = Vec::new();
    let mut saw_agents = false;
    let mut saw_steps = false;

    for (key_node, val_node) in entries {
        let Some(key) = key_node.as_str() else {
            errors.push(issue(
                "invalid_type",
                "",
                key_node.span.line,
                key_node.span.column,
                "todas las claves de nivel raíz deben ser texto",
            ));
            continue;
        };

        if is_locked_guarantee_key(key) {
            errors.push(issue(
                "guarantee_locked",
                key,
                key_node.span.line,
                key_node.span.column,
                format!(
                    "la clave '{key}' no es configurable: las garantías de Kern no se pueden desactivar"
                ),
            ));
            continue;
        }

        spans.insert(key.to_owned(), val_node.span);

        match key {
            "name" => {
                if let Some(s) = expect_string(val_node, "name", &mut errors) {
                    name = Some(s);
                }
            }
            "description" => {
                if let Some(s) = expect_string(val_node, "description", &mut errors) {
                    description = Some(s);
                }
            }
            "repos" => {
                repos = parse_repos(val_node, &mut spans, &mut errors);
            }
            "agents" => {
                saw_agents = true;
                agents = parse_agents(val_node, &mut spans, &mut errors);
            }
            "steps" => {
                saw_steps = true;
                let (parsed_steps, explicit) = parse_steps(val_node, &mut spans, &mut errors);
                steps = parsed_steps;
                explicit_step_ids = explicit;
            }
            unknown => {
                errors.push(issue(
                    "unknown_field",
                    unknown,
                    key_node.span.line,
                    key_node.span.column,
                    format!("campo desconocido '{unknown}' en la raíz del workflow"),
                ));
            }
        }
    }

    if name.is_none() && !errors.iter().any(|e| e.field == "name") {
        errors.push(issue(
            "missing_field",
            "name",
            root.span.line,
            root.span.column,
            "falta el campo obligatorio 'name'",
        ));
    }
    if description.is_none() && !errors.iter().any(|e| e.field == "description") {
        errors.push(issue(
            "missing_field",
            "description",
            root.span.line,
            root.span.column,
            "falta el campo obligatorio 'description'",
        ));
    }
    if !saw_agents {
        errors.push(issue(
            "missing_field",
            "agents",
            root.span.line,
            root.span.column,
            "falta la lista obligatoria 'agents'",
        ));
    }
    if !saw_steps {
        errors.push(issue(
            "missing_field",
            "steps",
            root.span.line,
            root.span.column,
            "falta la lista obligatoria 'steps'",
        ));
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ParsedWorkflow {
        workflow: Workflow {
            name: name.unwrap_or_default(),
            description: description.unwrap_or_default(),
            repos: repos.unwrap_or(WorkflowRepos::Setter),
            agents,
            steps,
        },
        root_span: root.span,
        field_spans: spans,
        explicit_step_ids,
    })
}

pub fn is_locked_guarantee_key(key: &str) -> bool {
    LOCKED_GUARANTEE_KEYS.contains(&key)
}

fn expect_string(
    node: &MarkedYaml,
    field: &str,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<String> {
    match &node.value {
        YamlValue::Scalar(YamlScalar::Str(s)) => Some(s.clone()),
        _ => {
            errors.push(issue(
                "invalid_type",
                field,
                node.span.line,
                node.span.column,
                format!(
                    "el campo '{field}' debe ser texto, se recibió {}",
                    node.type_label()
                ),
            ));
            None
        }
    }
}

fn expect_string_list(
    node: &MarkedYaml,
    field: &str,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<Vec<String>> {
    let Some(items) = node.as_sequence() else {
        errors.push(issue(
            "invalid_type",
            field,
            node.span.line,
            node.span.column,
            format!(
                "el campo '{field}' debe ser una lista de textos, se recibió {}",
                node.type_label()
            ),
        ));
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let item_field = format!("{field}[{idx}]");
        spans.insert(item_field.clone(), item.span);
        if let Some(s) = expect_string(item, &item_field, errors) {
            out.push(s);
        }
    }
    Some(out)
}

fn parse_repos(
    node: &MarkedYaml,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<WorkflowRepos> {
    match &node.value {
        YamlValue::Scalar(YamlScalar::Str(s)) if s == "setter" => Some(WorkflowRepos::Setter),
        YamlValue::Scalar(YamlScalar::Str(other)) => {
            errors.push(issue(
                "invalid_value",
                "repos",
                node.span.line,
                node.span.column,
                format!(
                    "valor inválido '{other}' para 'repos': usá 'setter' o una lista de nombres de repositorios"
                ),
            ));
            None
        }
        YamlValue::Sequence(_) => {
            expect_string_list(node, "repos", spans, errors).map(WorkflowRepos::Explicit)
        }
        _ => {
            errors.push(issue(
                "invalid_type",
                "repos",
                node.span.line,
                node.span.column,
                format!(
                    "el campo 'repos' debe ser 'setter' o una lista de repositorios, se recibió {}",
                    node.type_label()
                ),
            ));
            None
        }
    }
}

fn parse_agents(
    node: &MarkedYaml,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Vec<AgentDef> {
    let Some(items) = node.as_sequence() else {
        errors.push(issue(
            "invalid_type",
            "agents",
            node.span.line,
            node.span.column,
            format!(
                "el campo 'agents' debe ser una lista, se recibió {}",
                node.type_label()
            ),
        ));
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let prefix = format!("agents[{idx}]");
        spans.insert(prefix.clone(), item.span);
        let Some(entries) = item.as_mapping() else {
            errors.push(issue(
                "invalid_type",
                prefix,
                item.span.line,
                item.span.column,
                format!(
                    "cada agente debe ser un objeto YAML, se recibió {}",
                    item.type_label()
                ),
            ));
            continue;
        };

        let mut id: Option<String> = None;
        let mut name: Option<String> = None;
        let mut provider: Option<String> = None;
        let mut model: Option<String> = None;
        let mut models: Option<AgentModels> = None;
        let mut fallbacks: Vec<SizeModel> = Vec::new();
        let mut permissions: Option<AgentPermission> = None;
        let mut repos: Option<Vec<String>> = None;
        let mut responsibility: Option<String> = None;
        let mut rules: Vec<String> = Vec::new();
        let mut deliverable: Option<Deliverable> = None;

        for (k_node, v_node) in entries {
            let Some(key) = k_node.as_str() else {
                errors.push(issue(
                    "invalid_type",
                    prefix.clone(),
                    k_node.span.line,
                    k_node.span.column,
                    "las claves del agente deben ser texto",
                ));
                continue;
            };
            let field = format!("{prefix}.{key}");
            if is_locked_guarantee_key(key) {
                errors.push(issue(
                    "guarantee_locked",
                    field,
                    k_node.span.line,
                    k_node.span.column,
                    format!(
                        "la clave '{key}' no es configurable: las garantías de Kern no se pueden desactivar"
                    ),
                ));
                continue;
            }
            spans.insert(field.clone(), v_node.span);

            match key {
                "id" => id = expect_string(v_node, &field, errors),
                "name" => name = expect_string(v_node, &field, errors),
                "provider" => provider = expect_string(v_node, &field, errors),
                "model" => {
                    if !v_node.is_null() {
                        model = expect_string(v_node, &field, errors);
                    }
                }
                "models" => {
                    if !v_node.is_null() {
                        models = parse_agent_models(v_node, &field, spans, errors);
                    }
                }
                "fallbacks" => match v_node.as_sequence() {
                    Some(items) => {
                        for (index, item) in items.iter().enumerate() {
                            let item_field = format!("{field}[{index}]");
                            if let Some(model) = parse_size_model(item, &item_field, spans, errors)
                            {
                                fallbacks.push(model);
                            }
                        }
                    }
                    None if v_node.is_null() => {}
                    None => errors.push(issue(
                        "invalid_type",
                        field,
                        v_node.span.line,
                        v_node.span.column,
                        "'fallbacks' debe ser una lista de modelos".to_owned(),
                    )),
                },
                "permissions" => {
                    if let Some(s) = expect_string(v_node, &field, errors) {
                        match s.as_str() {
                            "read" => permissions = Some(AgentPermission::Read),
                            "write" => permissions = Some(AgentPermission::Write),
                            other => errors.push(issue(
                                "invalid_value",
                                field,
                                v_node.span.line,
                                v_node.span.column,
                                format!("permiso inválido '{other}': los valores permitidos son 'read' o 'write'"),
                            )),
                        }
                    }
                }
                "repos" => {
                    if !v_node.is_null() {
                        repos = expect_string_list(v_node, &field, spans, errors);
                    }
                }
                "responsibility" => responsibility = expect_string(v_node, &field, errors),
                "rules" => {
                    if !v_node.is_null()
                        && let Some(list) = expect_string_list(v_node, &field, spans, errors)
                    {
                        rules = list;
                    }
                }
                "deliverable" => {
                    if let Some(s) = expect_string(v_node, &field, errors) {
                        match s.as_str() {
                            "brief" => deliverable = Some(Deliverable::Brief),
                            "plan" => deliverable = Some(Deliverable::Plan),
                            "code" => deliverable = Some(Deliverable::Code),
                            "tests" => deliverable = Some(Deliverable::Tests),
                            "review" => deliverable = Some(Deliverable::Review),
                            "answer" => deliverable = Some(Deliverable::Answer),
                            other => errors.push(issue(
                                "invalid_value",
                                field,
                                v_node.span.line,
                                v_node.span.column,
                                format!(
                                    "entregable inválido '{other}': valores permitidos brief, plan, code, tests, review, answer"
                                ),
                            )),
                        }
                    }
                }
                unknown => {
                    errors.push(issue(
                        "unknown_field",
                        field,
                        k_node.span.line,
                        k_node.span.column,
                        format!("campo desconocido '{unknown}' en la definición del agente"),
                    ));
                }
            }
        }

        for (req_name, present) in [
            ("id", id.is_some()),
            ("name", name.is_some()),
            ("provider", provider.is_some()),
            ("permissions", permissions.is_some()),
            ("responsibility", responsibility.is_some()),
            ("deliverable", deliverable.is_some()),
        ] {
            let field = format!("{prefix}.{req_name}");
            if !present && !errors.iter().any(|e| e.field == field) {
                errors.push(issue(
                    "missing_field",
                    field,
                    item.span.line,
                    item.span.column,
                    format!("falta el campo obligatorio '{req_name}' en el agente"),
                ));
            }
        }

        if let (
            Some(id),
            Some(name),
            Some(provider),
            Some(permissions),
            Some(responsibility),
            Some(deliverable),
        ) = (id, name, provider, permissions, responsibility, deliverable)
        {
            out.push(AgentDef {
                id,
                name,
                provider,
                model,
                models,
                permissions,
                repos,
                responsibility,
                rules,
                deliverable,
                team_agent_id: None,
                project_rules: Vec::new(),
                session_rules: Vec::new(),
                fallbacks,
            });
        }
    }

    out
}

/// `models: { small|normal|delicate: { provider, model? } }`.
fn parse_agent_models(
    node: &MarkedYaml,
    field: &str,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<AgentModels> {
    let Some(entries) = node.as_mapping() else {
        errors.push(issue(
            "invalid_type",
            field,
            node.span.line,
            node.span.column,
            format!(
                "el campo '{field}' debe ser un objeto con los tamaños small, normal y delicate, se recibió {}",
                node.type_label()
            ),
        ));
        return None;
    };
    let mut models = AgentModels::default();
    for (k_node, v_node) in entries {
        let Some(size) = k_node.as_str() else {
            errors.push(issue(
                "invalid_type",
                field,
                k_node.span.line,
                k_node.span.column,
                "los tamaños de 'models' deben ser texto",
            ));
            continue;
        };
        let size_field = format!("{field}.{size}");
        spans.insert(size_field.clone(), v_node.span);
        let slot = match size {
            "small" => &mut models.small,
            "normal" => &mut models.normal,
            "delicate" => &mut models.delicate,
            other => {
                errors.push(issue(
                    "unknown_size",
                    size_field,
                    k_node.span.line,
                    k_node.span.column,
                    format!(
                        "tamaño desconocido '{other}' en 'models': los valores permitidos son small, normal y delicate"
                    ),
                ));
                continue;
            }
        };
        if v_node.is_null() {
            continue;
        }
        *slot = parse_size_model(v_node, &size_field, spans, errors);
    }
    Some(models)
}

fn parse_size_model(
    node: &MarkedYaml,
    field: &str,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<SizeModel> {
    let Some(entries) = node.as_mapping() else {
        errors.push(issue(
            "invalid_type",
            field,
            node.span.line,
            node.span.column,
            format!(
                "el campo '{field}' debe ser un objeto con 'provider' y 'model', se recibió {}",
                node.type_label()
            ),
        ));
        return None;
    };
    let mut provider = None;
    let mut model = None;
    for (k_node, v_node) in entries {
        let Some(key) = k_node.as_str() else {
            errors.push(issue(
                "invalid_type",
                field,
                k_node.span.line,
                k_node.span.column,
                "las claves del modelo deben ser texto",
            ));
            continue;
        };
        let key_field = format!("{field}.{key}");
        spans.insert(key_field.clone(), v_node.span);
        match key {
            "provider" => provider = expect_string(v_node, &key_field, errors),
            "model" => {
                if !v_node.is_null() {
                    model = expect_string(v_node, &key_field, errors);
                }
            }
            unknown => errors.push(issue(
                "unknown_field",
                key_field,
                k_node.span.line,
                k_node.span.column,
                format!("campo desconocido '{unknown}' en el modelo de un tamaño"),
            )),
        }
    }
    let Some(provider) = provider else {
        if !errors
            .iter()
            .any(|err| err.field == format!("{field}.provider"))
        {
            errors.push(issue(
                "missing_field",
                format!("{field}.provider"),
                node.span.line,
                node.span.column,
                format!("falta el campo obligatorio 'provider' en '{field}'"),
            ));
        }
        return None;
    };
    Some(SizeModel { provider, model })
}

fn parse_steps(
    node: &MarkedYaml,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> (Vec<Step>, Vec<bool>) {
    let Some(items) = node.as_sequence() else {
        errors.push(issue(
            "invalid_type",
            "steps",
            node.span.line,
            node.span.column,
            format!(
                "el campo 'steps' debe ser una lista, se recibió {}",
                node.type_label()
            ),
        ));
        return (Vec::new(), Vec::new());
    };

    let mut out = Vec::with_capacity(items.len());
    let mut explicit_ids = Vec::with_capacity(items.len());
    let mut derived_counts: BTreeMap<String, u32> = BTreeMap::new();

    for (idx, item) in items.iter().enumerate() {
        let prefix = format!("steps[{idx}]");
        spans.insert(prefix.clone(), item.span);
        let Some(entries) = item.as_mapping() else {
            errors.push(issue(
                "invalid_type",
                prefix,
                item.span.line,
                item.span.column,
                format!(
                    "cada paso debe ser un objeto YAML, se recibió {}",
                    item.type_label()
                ),
            ));
            continue;
        };

        let mut explicit_id: Option<String> = None;
        let mut agent_id: Option<String> = None;
        let mut approval_kind: Option<ApprovalKind> = None;
        let mut kern_kind: Option<KernStepKind> = None;
        let mut title: Option<String> = None;
        let mut instructions: Option<String> = None;
        let mut on_failure: Option<OnFailure> = None;
        let mut blocking_severities: Option<Vec<FindingSeverity>> = None;
        let mut fixes: Option<ReviewFixes> = None;
        let mut step_rules: Vec<String> = Vec::new();
        let mut branch: Option<String> = None;
        let mut kind_count = 0u32;

        for (k_node, v_node) in entries {
            let Some(key) = k_node.as_str() else {
                errors.push(issue(
                    "invalid_type",
                    prefix.clone(),
                    k_node.span.line,
                    k_node.span.column,
                    "las claves de un paso deben ser texto",
                ));
                continue;
            };
            let field = format!("{prefix}.{key}");
            if is_locked_guarantee_key(key) {
                errors.push(issue(
                    "guarantee_locked",
                    field,
                    k_node.span.line,
                    k_node.span.column,
                    format!(
                        "la clave '{key}' no es configurable: las garantías de Kern no se pueden desactivar"
                    ),
                ));
                continue;
            }
            spans.insert(field.clone(), v_node.span);

            match key {
                "id" => explicit_id = expect_string(v_node, &field, errors),
                "agent" => {
                    kind_count += 1;
                    agent_id = expect_string(v_node, &field, errors);
                }
                "approval" => {
                    kind_count += 1;
                    if let Some(s) = expect_string(v_node, &field, errors) {
                        match s.as_str() {
                            "brief" => approval_kind = Some(ApprovalKind::Brief),
                            "plan" => approval_kind = Some(ApprovalKind::Plan),
                            "delivery" => approval_kind = Some(ApprovalKind::Delivery),
                            "custom" => approval_kind = Some(ApprovalKind::Custom),
                            other => errors.push(issue(
                                "invalid_value",
                                field,
                                v_node.span.line,
                                v_node.span.column,
                                format!(
                                    "tipo de aprobación inválido '{other}': valores permitidos brief, plan, delivery, custom"
                                ),
                            )),
                        }
                    }
                }
                "kern" => {
                    kind_count += 1;
                    if let Some(s) = expect_string(v_node, &field, errors) {
                        match s.as_str() {
                            "checks" => kern_kind = Some(KernStepKind::Checks),
                            "functional_tests" => kern_kind = Some(KernStepKind::FunctionalTests),
                            "browser_tests" => kern_kind = Some(KernStepKind::BrowserTests),
                            "commit" => kern_kind = Some(KernStepKind::Commit),
                            "pull_request" => kern_kind = Some(KernStepKind::PullRequest),
                            "manual_verification" => {
                                kern_kind = Some(KernStepKind::ManualVerification);
                            }
                            other => errors.push(issue(
                                "invalid_value",
                                field,
                                v_node.span.line,
                                v_node.span.column,
                                format!(
                                    "paso kern inválido '{other}': valores permitidos checks, functional_tests, browser_tests, commit, pull_request, manual_verification"
                                ),
                            )),
                        }
                    }
                }
                "rules" => {
                    if !v_node.is_null()
                        && let Some(list) = expect_string_list(v_node, &field, spans, errors)
                    {
                        step_rules = list;
                    }
                }
                "branch" => branch = expect_string(v_node, &field, errors),
                "title" => title = expect_string(v_node, &field, errors),
                "instructions" => instructions = expect_string(v_node, &field, errors),
                "on_failure" => {
                    on_failure = parse_on_failure(v_node, &field, spans, errors);
                }
                "blocking_severities" => {
                    blocking_severities = parse_blocking_severities(v_node, &field, errors);
                }
                "fixes" => {
                    if let Some(s) = expect_string(v_node, &field, errors) {
                        match s.as_str() {
                            "small" => fixes = Some(ReviewFixes::Small),
                            other => errors.push(issue(
                                "invalid_value",
                                field,
                                v_node.span.line,
                                v_node.span.column,
                                format!("fixes inválido '{other}': el único valor es small"),
                            )),
                        }
                    }
                }
                unknown => {
                    errors.push(issue(
                        "unknown_field",
                        field,
                        k_node.span.line,
                        k_node.span.column,
                        format!("campo desconocido '{unknown}' en el paso"),
                    ));
                }
            }
        }

        if kind_count == 0 {
            errors.push(issue(
                "missing_step_kind",
                prefix.clone(),
                item.span.line,
                item.span.column,
                "cada paso debe declarar exactamente uno de 'agent', 'approval' o 'kern'",
            ));
            continue;
        }
        if kind_count > 1 {
            errors.push(issue(
                "multiple_step_kinds",
                prefix.clone(),
                item.span.line,
                item.span.column,
                "un paso no puede combinar 'agent', 'approval' y 'kern' a la vez",
            ));
            continue;
        }

        let (kind, default_base_id) = if let Some(aid) = agent_id {
            let base = aid.clone();
            (StepKind::Agent { agent_id: aid }, base)
        } else if let Some(ak) = approval_kind {
            let base = format!("approval_{}", ak.as_str());
            (
                StepKind::Approval {
                    approval: ak,
                    title,
                    instructions,
                },
                base,
            )
        } else if let Some(kk) = kern_kind {
            let base = kk.as_str().to_owned();
            (StepKind::Kern { kern: kk }, base)
        } else {
            continue;
        };

        let is_explicit = explicit_id.is_some();
        let step_id = match explicit_id {
            Some(id) => id,
            None => {
                let count = derived_counts.entry(default_base_id.clone()).or_insert(0);
                *count += 1;
                if *count == 1 {
                    default_base_id
                } else {
                    format!("{default_base_id}_{count}")
                }
            }
        };

        out.push(Step {
            id: step_id,
            kind,
            blocking_severities,
            on_failure,
            fixes,
            rules: step_rules,
            branch,
        });
        explicit_ids.push(is_explicit);
    }

    (out, explicit_ids)
}

fn parse_on_failure(
    node: &MarkedYaml,
    field_prefix: &str,
    spans: &mut BTreeMap<String, Span>,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<OnFailure> {
    let Some(entries) = node.as_mapping() else {
        errors.push(issue(
            "invalid_type",
            field_prefix,
            node.span.line,
            node.span.column,
            format!(
                "el campo '{field_prefix}' debe ser un objeto con 'go_to' y 'max_cycles', se recibió {}",
                node.type_label()
            ),
        ));
        return None;
    };

    let mut go_to: Option<String> = None;
    let mut max_cycles: Option<i64> = None;
    let mut escalate_to: Option<String> = None;

    for (k_node, v_node) in entries {
        let Some(key) = k_node.as_str() else {
            errors.push(issue(
                "invalid_type",
                field_prefix,
                k_node.span.line,
                k_node.span.column,
                "las claves de 'on_failure' deben ser texto",
            ));
            continue;
        };
        let field = format!("{field_prefix}.{key}");
        spans.insert(field.clone(), v_node.span);

        match key {
            "go_to" => go_to = expect_string(v_node, &field, errors),
            "escalate_to" => escalate_to = expect_string(v_node, &field, errors),
            "max_cycles" => match v_node.as_i64() {
                Some(n) => max_cycles = Some(n),
                None => errors.push(issue(
                    "invalid_type",
                    field,
                    v_node.span.line,
                    v_node.span.column,
                    format!(
                        "el campo 'max_cycles' debe ser un entero, se recibió {}",
                        v_node.type_label()
                    ),
                )),
            },
            unknown => errors.push(issue(
                "unknown_field",
                field,
                k_node.span.line,
                k_node.span.column,
                format!("campo desconocido '{unknown}' en 'on_failure'"),
            )),
        }
    }

    let go_to_field = format!("{field_prefix}.go_to");
    let max_field = format!("{field_prefix}.max_cycles");
    if go_to.is_none() && !errors.iter().any(|e| e.field == go_to_field) {
        errors.push(issue(
            "missing_field",
            go_to_field,
            node.span.line,
            node.span.column,
            "falta el campo obligatorio 'go_to' en 'on_failure'",
        ));
    }
    if max_cycles.is_none() && !errors.iter().any(|e| e.field == max_field) {
        errors.push(issue(
            "missing_field",
            max_field.clone(),
            node.span.line,
            node.span.column,
            "falta el campo obligatorio 'max_cycles' en 'on_failure'",
        ));
    }

    let go_to = go_to?;
    let raw_max = max_cycles?;
    if !(1..=10).contains(&raw_max) {
        let span = spans.get(&max_field).copied().unwrap_or(node.span);
        errors.push(issue(
            "invalid_max_cycles",
            max_field,
            span.line,
            span.column,
            format!("'max_cycles' debe estar entre 1 y 10 (se recibió {raw_max})"),
        ));
        return None;
    }

    Some(OnFailure {
        go_to,
        max_cycles: u32::try_from(raw_max).unwrap_or(1),
        escalate_to,
    })
}

fn parse_blocking_severities(
    node: &MarkedYaml,
    field: &str,
    errors: &mut Vec<WorkflowIssue>,
) -> Option<Vec<FindingSeverity>> {
    let Some(items) = node.as_sequence() else {
        errors.push(issue(
            "invalid_type",
            field,
            node.span.line,
            node.span.column,
            format!(
                "el campo '{field}' debe ser una lista de severidades, se recibió {}",
                node.type_label()
            ),
        ));
        return None;
    };
    let mut out = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let item_field = format!("{field}[{idx}]");
        let Some(raw) = item.as_str() else {
            errors.push(issue(
                "invalid_type",
                item_field,
                item.span.line,
                item.span.column,
                "cada severidad bloqueante debe ser texto",
            ));
            continue;
        };
        match FindingSeverity::parse_yaml(raw) {
            Some(severity) => out.push(severity),
            None => errors.push(issue(
                "invalid_value",
                item_field,
                item.span.line,
                item.span.column,
                format!(
                    "severidad inválida '{raw}': valores permitidos CRITICAL, HIGH, MEDIUM, LOW"
                ),
            )),
        }
    }
    Some(out)
}
