//! Built-in workflow templates and base agent prompts embedded into the binary.

use protocol::{WorkflowTemplateInfo, WorkflowTemplateSource};

use crate::workflow_validate::parse_and_validate_workflow;

pub const TEMPLATE_COMPLETO_YAML: &str = include_str!("../../../templates/completo.yaml");
pub const TEMPLATE_SOLO_BACK_YAML: &str = include_str!("../../../templates/solo-back.yaml");
pub const TEMPLATE_SOLO_FRONT_YAML: &str = include_str!("../../../templates/solo-front.yaml");
pub const TEMPLATE_HOTFIX_YAML: &str = include_str!("../../../templates/hotfix.yaml");
pub const TEMPLATE_INVESTIGAR_YAML: &str = include_str!("../../../templates/investigar.yaml");

pub const PROMPT_SETTER_MD: &str = include_str!("../../../prompts/setter.md");
pub const PROMPT_DEFAULT_MD: &str = include_str!("../../../prompts/default.md");
pub const PROMPT_DEVELOPER_MD: &str = include_str!("../../../prompts/developer.md");
pub const PROMPT_REVIEWER_MD: &str = include_str!("../../../prompts/reviewer.md");

const BUILTIN_SPECS: [(&str, &str); 5] = [
    ("completo", TEMPLATE_COMPLETO_YAML),
    ("solo-back", TEMPLATE_SOLO_BACK_YAML),
    ("solo-front", TEMPLATE_SOLO_FRONT_YAML),
    ("hotfix", TEMPLATE_HOTFIX_YAML),
    ("investigar", TEMPLATE_INVESTIGAR_YAML),
];

/// Returns all five built-in workflow templates bundled with Kern.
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
        "developer" => PROMPT_DEVELOPER_MD,
        "reviewer" => PROMPT_REVIEWER_MD,
        _ => PROMPT_DEFAULT_MD,
    }
}
