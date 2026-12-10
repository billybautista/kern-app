//! Which workflow a task starts with: its own, the one of its project, or the
//! default. A small loose task without one of its own takes the short route.

use std::collections::BTreeSet;

use store::{FeatureRoleAssignment, StartSnapshot};

use crate::builtin_templates::{TEMPLATE_COMPLETO_YAML, TEMPLATE_CORTO_YAML};
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::workflow_model::{AgentPermission, Workflow, WorkflowValidationContext};
use crate::workflow_validate::parse_and_validate_workflow;
use crate::workflow_yaml::render_workflow_yaml;

pub(crate) struct Resolved {
    pub workflow: Workflow,
    pub yaml: String,
    /// What the first start has to save. `None` for a task with its own workflow.
    pub snapshot: Option<StartSnapshot>,
}

pub(crate) async fn resolve(
    shared: &EngineShared,
    feature_id: &str,
    short: bool,
    backlog: bool,
) -> Result<Resolved, EngineError> {
    if let Some(own) = shared.store.get_feature_workflow(feature_id).await? {
        return Ok(Resolved {
            workflow: crate::workflow_model::stored_workflow(&own.model_json).ok_or_else(|| {
                EngineError::InvalidState(crate::workflow_model::LEGACY_WORKFLOW_REASON.to_owned())
            })?,
            yaml: own.yaml,
            snapshot: None,
        });
    }
    let feature = shared.store.get_feature(feature_id).await?;
    let thread = shared.store.thread_of_feature(feature_id).await?;
    let project = shared.store.get_project(&thread.project_id).await?;
    // What the user confirmed with the plan: the route and the exceptions to
    // the workflow of the project. A project with its own workflow keeps it.
    let plan = crate::thread_backlog::latest_confirmed(shared, &thread.id).await?;
    let short = short
        || (project.workflow_yaml.is_none()
            && plan.as_ref().and_then(|plan| plan.route) == Some(protocol::WorkflowRoute::Short));
    let known: BTreeSet<String> = shared
        .store
        .feature_workspace(feature_id)
        .await?
        .repositories
        .into_iter()
        .map(|repo| repo.name)
        .collect();
    let context = WorkflowValidationContext {
        known_repos: (!known.is_empty()).then_some(known),
        known_providers: None,
        resolved_repos: None,
    };
    let parse = |yaml: &str| {
        parse_and_validate_workflow(yaml, Some(&context)).map_err(EngineError::WorkflowInvalid)
    };

    let (mut workflow, written, source) = match (&project.workflow_yaml, &shared.backlog_workflow) {
        (Some(yaml), _) => (parse(yaml)?, Some(yaml.clone()), "project"),
        (None, Some(yaml)) if backlog => (parse(yaml)?, Some(yaml.clone()), "custom"),
        _ => (parse(TEMPLATE_COMPLETO_YAML)?, None, "builtin"),
    };
    // The team plays what Kern ships; a workflow the user wrote keeps its agents.
    let team = crate::team_workflow::load(shared, &feature.workspace_id, Some(&project.id)).await?;
    let assignee = plan.as_ref().and_then(|plan| {
        plan.items
            .iter()
            .find(|item| item.feature_id.as_deref() == Some(feature_id))
            .and_then(|item| item.assignee.clone())
    });
    let session = plan
        .as_ref()
        .map(|plan| plan.team_advice.clone())
        .unwrap_or_default();
    if written.is_none() {
        team.apply(&mut workflow, assignee.as_deref(), &session);
    }
    let (workflow, yaml, source) = if short {
        let mut corto = parse(TEMPLATE_CORTO_YAML)?;
        if project.workflow_yaml.is_none() {
            team.apply(&mut corto, assignee.as_deref(), &session);
        } else {
            take_models(&mut corto, &workflow);
        }
        let yaml = render_workflow_yaml(&corto);
        (corto, yaml, "short")
    } else {
        // A built-in keeps its text; the models that run are the ones in the model.
        let yaml = written.unwrap_or_else(|| TEMPLATE_COMPLETO_YAML.to_owned());
        (workflow, yaml, source)
    };

    let mut workflow = workflow;
    if let Some(plan) = &plan {
        crate::workflow_proposal::apply_advice(&mut workflow, &plan.advice);
    }
    let assignments = workflow
        .agents
        .iter()
        // The Setter already ran: its provider stays the one of its session.
        .filter(|agent| agent.id != "setter")
        .map(|agent| FeatureRoleAssignment {
            feature_id: feature_id.to_owned(),
            role_id: agent.id.clone(),
            provider_id: agent.provider.clone(),
            model_id: agent.model.clone(),
            permissions: Some(
                match agent.permissions {
                    AgentPermission::Read => "read",
                    AgentPermission::Write => "write",
                }
                .to_owned(),
            ),
        })
        .collect();
    let snapshot = StartSnapshot {
        name: workflow.name.clone(),
        source: source.to_owned(),
        yaml: yaml.clone(),
        model_json: serde_json::to_string(&workflow)?,
        assignments,
    };
    Ok(Resolved {
        workflow,
        yaml,
        snapshot: Some(snapshot),
    })
}

/// The short route runs with the agents the project chose for the same work.
fn take_models(short: &mut Workflow, project: &Workflow) {
    for agent in &mut short.agents {
        if let Some(chosen) = project
            .agents
            .iter()
            .find(|candidate| candidate.deliverable == agent.deliverable)
        {
            agent.provider.clone_from(&chosen.provider);
            agent.model.clone_from(&chosen.model);
        }
    }
}
