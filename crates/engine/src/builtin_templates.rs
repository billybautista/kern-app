//! Built-in workflow templates and base agent prompts embedded into the binary.

use protocol::{WorkflowTemplateInfo, WorkflowTemplateSource};

use crate::workflow_model::Deliverable;
use crate::workflow_validate::parse_and_validate_workflow;

pub const TEMPLATE_COMPLETO_YAML: &str = include_str!("../../../templates/completo.yaml");
pub const TEMPLATE_SOLO_BACK_YAML: &str = include_str!("../../../templates/solo-back.yaml");
pub const TEMPLATE_SOLO_FRONT_YAML: &str = include_str!("../../../templates/solo-front.yaml");
pub const TEMPLATE_HOTFIX_YAML: &str = include_str!("../../../templates/hotfix.yaml");
pub const TEMPLATE_INVESTIGAR_YAML: &str = include_str!("../../../templates/investigar.yaml");
pub const TEMPLATE_RAPIDO_YAML: &str = include_str!("../../../templates/rapido.yaml");
/// The route of a small task. It is not in the catalog: Kern picks it.
pub const TEMPLATE_CORTO_YAML: &str = include_str!("../../../templates/corto.yaml");

pub const PROMPT_ORCHESTRATOR_MD: &str = include_str!("../../../prompts/orchestrator.md");
pub const PROMPT_SETTER_MD: &str = include_str!("../../../prompts/setter.md");
pub const PROMPT_DEFAULT_MD: &str = include_str!("../../../prompts/default.md");
pub const PROMPT_ARCHITECT_MD: &str = include_str!("../../../prompts/architect.md");
pub const PROMPT_DEVELOPER_MD: &str = include_str!("../../../prompts/developer.md");
pub const PROMPT_QA_MD: &str = include_str!("../../../prompts/qa.md");
pub const PROMPT_REVIEWER_MD: &str = include_str!("../../../prompts/reviewer.md");

const BUILTIN_SPECS: [(&str, &str); 6] = [
    ("completo", TEMPLATE_COMPLETO_YAML),
    ("rapido", TEMPLATE_RAPIDO_YAML),
    ("solo-back", TEMPLATE_SOLO_BACK_YAML),
    ("solo-front", TEMPLATE_SOLO_FRONT_YAML),
    ("hotfix", TEMPLATE_HOTFIX_YAML),
    ("investigar", TEMPLATE_INVESTIGAR_YAML),
];

/// Returns all the built-in workflow templates bundled with Kern.
pub fn builtin_templates() -> Vec<WorkflowTemplateInfo> {
    BUILTIN_SPECS
        .iter()
        .map(|&(id, yaml)| {
            let (name, description) = match parse_and_validate_workflow(yaml, None) {
                Ok(wf) => (wf.name, wf.description),
                Err(_) => (id.to_owned(), String::new()),
            };
            WorkflowTemplateInfo {
                id: id.to_owned(),
                name,
                description,
                source: WorkflowTemplateSource::Builtin,
                repo_id: None,
                yaml: yaml.to_owned(),
            }
        })
        .collect()
}

/// Looks up one built-in template by its stable identifier (e.g. `"completo"`).
pub fn find_builtin_template(id: &str) -> Option<WorkflowTemplateInfo> {
    builtin_templates().into_iter().find(|t| t.id == id)
}

/// Returns the embedded base prompt for `agent_id`, falling back to `prompts/default.md`.
pub fn builtin_prompt(agent_id: &str) -> &'static str {
    match agent_id {
        "setter" => PROMPT_SETTER_MD,
        "architect" => PROMPT_ARCHITECT_MD,
        "developer" | "backend" | "frontend" => PROMPT_DEVELOPER_MD,
        "qa" => PROMPT_QA_MD,
        "reviewer" => PROMPT_REVIEWER_MD,
        _ => PROMPT_DEFAULT_MD,
    }
}

/// Resolves the base prompt from the deliverable so generated agent ids still
/// get the Architect, Developer or QA instructions.
pub fn builtin_prompt_for(agent_id: &str, deliverable: Deliverable) -> &'static str {
    match deliverable {
        Deliverable::Brief => PROMPT_SETTER_MD,
        Deliverable::Plan => PROMPT_ARCHITECT_MD,
        Deliverable::Code => PROMPT_DEVELOPER_MD,
        Deliverable::Tests => PROMPT_QA_MD,
        Deliverable::Review => PROMPT_REVIEWER_MD,
        Deliverable::Answer => builtin_prompt(agent_id),
    }
}
