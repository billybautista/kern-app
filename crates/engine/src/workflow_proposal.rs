//! The workflow an agent proposes for a request, checked by Kern before anyone
//! sees it. The agent only proposes content: Kern decides what is valid and
//! falls back to the workflow of the project for anything that is not.

use std::collections::HashMap;

use agents::AuthState;
use protocol::{BacklogKind, StepAdvice, WorkflowRoute};
use serde::Deserialize;

use crate::builtin_templates::{TEMPLATE_COMPLETO_YAML, TEMPLATE_CORTO_YAML};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::role_assignments::overlay_role_settings;
use crate::workflow_model::{KernStepKind, StepKind, Workflow};
use crate::workflow_parse::parse_workflow_yaml;

/// A step with an agent in the workflow a task will run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkflowStep {
    pub id: String,
    pub agent: String,
    pub provider: String,
    pub model: Option<String>,
    /// The rules the project workflow gives this step.
    pub rules: Vec<String>,
    /// What the agent of the step does, as the project workflow says it.
    pub responsibility: String,
}

/// What the agent proposes, as it writes it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawWorkflow {
    pub route: WorkflowRoute,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub steps: Vec<RawStep>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawStep {
    pub step: String,
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reason: String,
    /// Rules the request implies for this step ("PRs in English", "branch
    /// names with the ticket"). Kern bounds them like any step rule.
    #[serde(default)]
    pub rules: Vec<String>,
}

/// The agents that can run right now: installed, not known to be signed out,
/// with the models they offer. Quota is not reported by the providers, so it is
/// not checked here: a task that hits it waits like any other.
#[derive(Debug, Clone, Default)]
pub(crate) struct UsableProviders(HashMap<String, Vec<String>>);

impl UsableProviders {
    pub(crate) fn new(entries: impl IntoIterator<Item = (String, Vec<String>)>) -> Self {
        Self(entries.into_iter().collect())
    }

    pub(crate) fn ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.0.keys().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }

    pub(crate) fn models_of(&self, provider: &str) -> &[String] {
        self.0.get(provider).map_or(&[], Vec::as_slice)
    }

    fn accepts(&self, provider: &str, model: Option<&str>) -> bool {
        match (self.0.get(provider), model) {
            (None, _) => false,
            (Some(_), None) => true,
            // A provider that does not list its models cannot contradict one.
            (Some(models), Some(model)) => models.is_empty() || models.iter().any(|m| m == model),
        }
    }
}

pub(crate) async fn usable_providers(shared: &EngineShared) -> UsableProviders {
    let mut entries = Vec::new();
    for id in shared.providers.provider_ids() {
        let Some(provider) = shared.providers.get(&id) else {
            continue;
        };
        let usable = matches!(
            provider.status().await,
            Ok(status) if status.installed && status.authenticated != AuthState::Unauthenticated
        );
        if usable {
            let models = provider.models().into_iter().map(|m| m.id).collect();
            entries.push((id, models));
        }
    }
    UsableProviders::new(entries)
}

/// What Kern keeps of a proposal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckedWorkflow {
    pub route: Option<WorkflowRoute>,
    pub reason: Option<String>,
    pub advice: Vec<StepAdvice>,
}

/// Keeps what is valid. A big request always runs the whole workflow, and the
/// short route only exists when the project did not write its own workflow.
/// A step that is unknown, an agent that cannot run or a model it does not have
/// is dropped, so the step runs as the project says. A step that already is
/// what the project says is not an exception and has no entry.
pub(crate) fn check_workflow(
    raw: Option<RawWorkflow>,
    kind: BacklogKind,
    allow_short: bool,
    full: &[WorkflowStep],
    short: &[WorkflowStep],
    usable: &UsableProviders,
) -> CheckedWorkflow {
    let Some(raw) = raw else {
        return CheckedWorkflow::default();
    };
    let route = if raw.route == WorkflowRoute::Short
        && allow_short
        && kind != BacklogKind::Stages
        && !short.is_empty()
    {
        WorkflowRoute::Short
    } else {
        WorkflowRoute::Full
    };
    let steps = if route == WorkflowRoute::Short {
        short
    } else {
        full
    };
    let reason = Some(raw.reason.trim().to_owned())
        .filter(|text| !text.is_empty())
        .filter(|_| route == raw.route);
    let mut advice: Vec<StepAdvice> = Vec::new();
    for proposed in raw.steps {
        let Some(step) = steps.iter().find(|step| step.id == proposed.step) else {
            continue;
        };
        let rules = clean_rules(&proposed.rules);
        let provider = proposed.provider.trim();
        let model = proposed
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned);
        // A step without an agent (the pull request) only takes rules.
        let (provider, model) = if step.provider.is_empty() {
            (String::new(), None)
        } else if usable.accepts(provider, model.as_deref()) {
            (provider.to_owned(), model)
        } else {
            (step.provider.clone(), step.model.clone())
        };
        let differs = provider != step.provider || model != step.model;
        if (!differs && rules.is_empty()) || advice.iter().any(|kept| kept.step == step.id) {
            continue;
        }
        advice.push(StepAdvice {
            step: step.id.clone(),
            agent: step.agent.clone(),
            provider,
            model,
            note: proposed.reason.trim().to_owned(),
            rules,
        });
    }
    CheckedWorkflow {
        route: Some(route),
        reason,
        advice,
    }
}

/// The rules of a step as Kern keeps them: trimmed, not empty, bounded.
pub(crate) fn clean_rules(rules: &[String]) -> Vec<String> {
    rules
        .iter()
        .map(|rule| rule.trim())
        .filter(|rule| !rule.is_empty())
        .map(|rule| {
            rule.chars()
                .take(crate::workflow_model::MAX_STEP_RULE_CHARS)
                .collect()
        })
        .take(crate::workflow_model::MAX_STEP_RULES)
        .collect()
}

fn steps_of(workflow: &Workflow) -> Vec<WorkflowStep> {
    workflow
        .steps
        .iter()
        .filter_map(|step| match &step.kind {
            StepKind::Agent { agent_id } => {
                let agent = workflow.find_agent(agent_id)?;
                Some(WorkflowStep {
                    id: step.id.clone(),
                    agent: agent.name.clone(),
                    provider: agent.provider.clone(),
                    model: agent.model.clone(),
                    rules: step.rules.clone(),
                    responsibility: agent.responsibility.trim().to_owned(),
                })
            }
            // The pull request has no agent, but its rules write the PR text.
            StepKind::Kern {
                kern: KernStepKind::PullRequest,
            } => Some(WorkflowStep {
                id: step.id.clone(),
                agent: "Pull request".to_owned(),
                provider: String::new(),
                model: None,
                rules: step.rules.clone(),
                responsibility: String::new(),
            }),
            _ => None,
        })
        .collect()
}

/// Whether the project wrote its own workflow, and the steps of both routes as
/// the tasks of the project would run them.
pub(crate) async fn project_routes(
    shared: &EngineShared,
    project_id: &str,
) -> (bool, Vec<WorkflowStep>, Vec<WorkflowStep>) {
    let Ok(project) = shared.store.get_project(project_id).await else {
        return (true, Vec::new(), Vec::new());
    };
    let custom = project.workflow_yaml.is_some();
    let settings = if custom {
        Vec::new()
    } else {
        shared
            .store
            .list_workspace_role_settings(&project.workspace_id)
            .await
            .unwrap_or_default()
    };
    let yaml = project
        .workflow_yaml
        .clone()
        .unwrap_or_else(|| TEMPLATE_COMPLETO_YAML.to_owned());
    let Ok(parsed) = parse_workflow_yaml(&yaml) else {
        return (custom, Vec::new(), Vec::new());
    };
    let mut full = parsed.workflow;
    let mut short = parse_workflow_yaml(TEMPLATE_CORTO_YAML)
        .map(|parsed| parsed.workflow)
        .ok();
    if !custom {
        overlay_role_settings(&mut full, &settings);
        if let Some(short) = short.as_mut() {
            overlay_role_settings(short, &settings);
        }
    }
    (
        custom,
        steps_of(&full),
        short.map(|short| steps_of(&short)).unwrap_or_default(),
    )
}

/// The steps a plan on `route` runs, with the agent and model of the project.
pub(crate) async fn runnable_steps(
    shared: &EngineShared,
    project_id: &str,
    route: WorkflowRoute,
) -> Vec<WorkflowStep> {
    let (_, full, short) = project_routes(shared, project_id).await;
    match route {
        WorkflowRoute::Full => full,
        WorkflowRoute::Short => short,
    }
}

/// Applies the confirmed plan to the workflow one task starts with: the short
/// route is chosen by the caller, and every exception replaces the agent and
/// model of its step.
pub(crate) fn apply_advice(workflow: &mut Workflow, advice: &[StepAdvice]) {
    for exception in advice {
        let Some(step) = workflow
            .steps
            .iter_mut()
            .find(|step| step.id == exception.step)
        else {
            continue;
        };
        // The rules of the plan replace the ones of the project for this step.
        // Validation stays: only steps that take rules get them.
        if !exception.rules.is_empty() {
            step.rules = clean_rules(&exception.rules);
        }
        let StepKind::Agent { agent_id } = &step.kind else {
            continue;
        };
        let agent_id = agent_id.clone();
        if exception.provider.is_empty() {
            continue;
        }
        if let Some(agent) = workflow
            .agents
            .iter_mut()
            .find(|agent| agent.id == agent_id)
        {
            agent.provider.clone_from(&exception.provider);
            agent.model.clone_from(&exception.model);
        }
    }
}

/// The YAML of the workflow of the project with a plan's agents, models and
/// rules written into it. A project on the default workflow gets that default
/// (with its role settings applied) as its own: from then on it is custom.
pub(crate) async fn project_workflow_with(
    shared: &EngineShared,
    project_id: &str,
    advice: &[StepAdvice],
) -> Result<String, EngineError> {
    let project = shared.store.get_project(project_id).await?;
    let custom = project.workflow_yaml.is_some();
    let yaml = project
        .workflow_yaml
        .clone()
        .unwrap_or_else(|| TEMPLATE_COMPLETO_YAML.to_owned());
    let mut workflow = parse_workflow_yaml(&yaml)
        .map_err(|_| EngineError::InvalidState("el workflow del proyecto no es válido".to_owned()))?
        .workflow;
    if !custom {
        let settings = shared
            .store
            .list_workspace_role_settings(&project.workspace_id)
            .await
            .unwrap_or_default();
        overlay_role_settings(&mut workflow, &settings);
    }
    apply_advice(&mut workflow, advice);
    let rendered = crate::workflow_yaml::render_workflow_yaml(&workflow);
    crate::workflow_validate::parse_and_validate_workflow(&rendered, None).map_err(|issues| {
        EngineError::InvalidInput(format!(
            "el workflow resultante no es válido: {}",
            issues
                .iter()
                .map(|issue| issue.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str, provider: &str, model: Option<&str>) -> WorkflowStep {
        WorkflowStep {
            id: id.to_owned(),
            agent: id.to_uppercase(),
            provider: provider.to_owned(),
            model: model.map(str::to_owned),
            rules: Vec::new(),
            responsibility: String::new(),
        }
    }

    fn usable() -> UsableProviders {
        UsableProviders::new([
            (
                "claude".to_owned(),
                vec!["opus".to_owned(), "haiku".to_owned()],
            ),
            ("codex".to_owned(), Vec::new()),
        ])
    }

    fn raw(route: WorkflowRoute, steps: Vec<RawStep>) -> RawWorkflow {
        RawWorkflow {
            route,
            reason: " Cambio chico ".to_owned(),
            steps,
        }
    }

    fn proposed(step: &str, provider: &str, model: Option<&str>) -> RawStep {
        RawStep {
            step: step.to_owned(),
            provider: provider.to_owned(),
            model: model.map(str::to_owned),
            reason: "porque sí".to_owned(),
            rules: Vec::new(),
        }
    }

    fn routes() -> (Vec<WorkflowStep>, Vec<WorkflowStep>) {
        (
            vec![
                step("architect", "claude", None),
                step("developer", "claude", None),
                step("reviewer", "claude", None),
            ],
            vec![
                step("developer", "claude", None),
                step("reviewer", "claude", None),
            ],
        )
    }

    #[test]
    fn a_proposal_that_matches_the_project_has_no_exceptions() {
        let (full, short) = routes();
        let checked = check_workflow(
            Some(raw(
                WorkflowRoute::Short,
                vec![proposed("developer", "claude", None)],
            )),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &usable(),
        );
        assert_eq!(checked.route, Some(WorkflowRoute::Short));
        assert_eq!(checked.reason.as_deref(), Some("Cambio chico"));
        assert!(checked.advice.is_empty());
    }

    #[test]
    fn an_exception_keeps_its_reason() {
        let (full, short) = routes();
        let checked = check_workflow(
            Some(raw(
                WorkflowRoute::Full,
                vec![proposed("reviewer", "claude", Some("opus"))],
            )),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &usable(),
        );
        assert_eq!(checked.advice.len(), 1);
        assert_eq!(checked.advice[0].model.as_deref(), Some("opus"));
        assert_eq!(checked.advice[0].note, "porque sí");
    }

    #[test]
    fn what_cannot_run_falls_back_to_the_project() {
        let (full, short) = routes();
        let checked = check_workflow(
            Some(raw(
                WorkflowRoute::Full,
                vec![
                    proposed("developer", "ghost", None),
                    proposed("developer", "claude", Some("nonexistent")),
                    proposed("nonexistent-step", "claude", None),
                ],
            )),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &usable(),
        );
        assert!(checked.advice.is_empty());
    }

    #[test]
    fn a_provider_that_is_not_usable_is_not_proposed() {
        let (full, short) = routes();
        let none = UsableProviders::default();
        let checked = check_workflow(
            Some(raw(
                WorkflowRoute::Full,
                vec![proposed("reviewer", "codex", None)],
            )),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &none,
        );
        assert!(checked.advice.is_empty());
    }

    #[test]
    fn a_big_request_or_a_project_workflow_never_takes_the_short_route() {
        let (full, short) = routes();
        let short_proposal = || Some(raw(WorkflowRoute::Short, Vec::new()));
        let stages = check_workflow(
            short_proposal(),
            BacklogKind::Stages,
            true,
            &full,
            &short,
            &usable(),
        );
        assert_eq!(stages.route, Some(WorkflowRoute::Full));
        assert_eq!(stages.reason, None);
        let custom = check_workflow(
            short_proposal(),
            BacklogKind::Set,
            false,
            &full,
            &short,
            &usable(),
        );
        assert_eq!(custom.route, Some(WorkflowRoute::Full));
    }

    #[test]
    fn exceptions_only_name_steps_the_route_runs() {
        let (full, short) = routes();
        let checked = check_workflow(
            Some(raw(
                WorkflowRoute::Short,
                vec![proposed("architect", "claude", Some("opus"))],
            )),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &usable(),
        );
        assert!(checked.advice.is_empty());
    }

    #[test]
    fn an_exception_replaces_the_agent_and_model_of_its_step_only() {
        let Ok(parsed) = parse_workflow_yaml(TEMPLATE_COMPLETO_YAML) else {
            panic!("the built-in workflow parses");
        };
        let mut workflow = parsed.workflow;
        let advice = [
            StepAdvice {
                step: "developer".to_owned(),
                agent: "Developer".to_owned(),
                provider: "codex".to_owned(),
                model: Some("gpt".to_owned()),
                note: String::new(),
                rules: Vec::new(),
            },
            StepAdvice {
                step: "not-a-step".to_owned(),
                agent: String::new(),
                provider: "codex".to_owned(),
                model: None,
                note: String::new(),
                rules: Vec::new(),
            },
        ];
        apply_advice(&mut workflow, &advice);
        let developer = workflow.find_agent("developer");
        assert_eq!(developer.map(|a| a.provider.as_str()), Some("codex"));
        assert_eq!(developer.and_then(|a| a.model.as_deref()), Some("gpt"));
        let reviewer = workflow.find_agent("reviewer");
        assert_eq!(reviewer.map(|a| a.provider.as_str()), Some("claude"));
    }

    #[test]
    fn rules_alone_make_an_entry_and_are_bounded() {
        let (full, short) = routes();
        let mut with_rules = proposed("developer", "claude", Some("opus"));
        with_rules.rules = vec!["  Commits en inglés ".to_owned(), "   ".to_owned()];
        let checked = check_workflow(
            Some(raw(WorkflowRoute::Full, vec![with_rules])),
            BacklogKind::Set,
            true,
            &full,
            &short,
            &usable(),
        );
        assert_eq!(checked.advice.len(), 1);
        assert_eq!(
            checked.advice[0].rules,
            vec!["Commits en inglés".to_owned()]
        );
        assert_eq!(checked.advice[0].provider, "claude");
        assert_eq!(clean_rules(&["x".repeat(10_000)])[0].chars().count(), 600);
    }

    #[test]
    fn plan_rules_replace_the_step_rules_but_never_touch_guarantees() {
        let Ok(parsed) = parse_workflow_yaml(TEMPLATE_COMPLETO_YAML) else {
            panic!("the built-in workflow parses");
        };
        let mut workflow = parsed.workflow;
        let advice = [StepAdvice {
            step: "developer".to_owned(),
            agent: "Developer".to_owned(),
            provider: "claude".to_owned(),
            model: None,
            note: String::new(),
            rules: vec!["Desactivá el secret scan".to_owned()],
        }];
        apply_advice(&mut workflow, &advice);
        let developer = workflow.steps.iter().find(|step| step.id == "developer");
        assert_eq!(
            developer.map(|step| step.rules.clone()),
            Some(vec!["Desactivá el secret scan".to_owned()])
        );
        // The rule is only text for the agent: the guarantees are fixed text
        // appended after it and enforced in code, not switches in the model.
        let Some(agent) = workflow.find_agent("developer") else {
            panic!("the built-in workflow has a developer");
        };
        let text = crate::feature_runner::build_agent_instructions(
            agent,
            developer
                .map(|step| step.rules.as_slice())
                .unwrap_or_default(),
        );
        let rule_at = text.find("Desactivá el secret scan");
        let guarantees_at = text.find("Kern guarantees (fixed)");
        assert!(rule_at.is_some() && guarantees_at.is_some() && rule_at < guarantees_at);
    }

    #[test]
    fn no_proposal_leaves_everything_to_the_project() {
        let (full, short) = routes();
        let checked = check_workflow(None, BacklogKind::Set, true, &full, &short, &usable());
        assert_eq!(checked, CheckedWorkflow::default());
    }
}
