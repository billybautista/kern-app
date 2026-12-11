//! The backlog of a session: saved after checking it, and read back with the
//! waves it can run in, given where each of its tasks is.

use std::str::FromStr;

use kern_core::{BacklogEntry, FeatureStatus, WorkState, Zone, plan_waves, validate_backlog};
use protocol::{
    Backlog, BacklogItem, BacklogStage, Brief, BriefAcceptanceCriterion, BriefAffectedRepo,
    BriefUseCase, TaskSizeInfo, ThreadBacklogResult, ThreadBacklogSaveParams,
    ThreadBacklogVersionsResult, ThreadPlanAdviseParams, ThreadPlanClassifyParams,
    ThreadWavesResult, Understanding, VerificationMethod,
};
use serde::{Deserialize, Serialize};
use store::{BacklogRecord, TaskTarget};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::feature_summary::feature_to_summary;

/// What a version says besides its tasks.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Notes {
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub stages: Vec<BacklogStage>,
    /// Only the steps that differ from the workflow of the project.
    #[serde(default)]
    pub advice: Vec<protocol::StepAdvice>,
    #[serde(default)]
    pub route: Option<protocol::WorkflowRoute>,
    #[serde(default)]
    pub route_reason: Option<String>,
    /// Missing in versions saved before the plan had steps: those are about tasks.
    #[serde(default)]
    pub phase: protocol::BacklogPhase,
    #[serde(default)]
    pub understanding: Option<protocol::Understanding>,
    /// The user's classification, when it differs from what the tasks say.
    #[serde(default)]
    pub kind: Option<protocol::BacklogKind>,
    /// The change of the user that produced this version.
    #[serde(default)]
    pub edit: Option<protocol::PlanEdit>,
    /// What the agents of the team do differently in this session.
    #[serde(default)]
    pub team_advice: Vec<protocol::AgentAdvice>,
    /// Missing in plans saved before it existed: those deliver together.
    #[serde(default)]
    pub delivery: Option<protocol::DeliveryMode>,
    #[serde(default)]
    pub delivery_reason: Option<String>,
    /// Missing in plans made before levels: those confirm each step apart.
    #[serde(default)]
    pub level: Option<protocol::PlanLevel>,
    #[serde(default)]
    pub team_reason: Option<String>,
    /// Missing in plans made before seats: those give tasks to agents.
    #[serde(default)]
    pub seats: Vec<protocol::PlanSeat>,
}

/// One item is a task, stages are stages, anything else is a set of tasks.
fn kind_of(
    items: &[BacklogItem],
    stages: &[BacklogStage],
    chosen: Option<protocol::BacklogKind>,
) -> protocol::BacklogKind {
    if let Some(kind) = chosen {
        kind
    } else if !stages.is_empty() {
        protocol::BacklogKind::Stages
    } else if items.len() == 1 {
        protocol::BacklogKind::Task
    } else {
        protocol::BacklogKind::Set
    }
}

pub(crate) async fn get(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<ThreadBacklogResult, EngineError> {
    let branch = shared.store.thread_integration_branch(thread_id).await?;
    let backlog = match shared.store.latest_thread_backlog(thread_id).await? {
        Some(record) => {
            let mut plan = backlog(record, branch)?;
            fill_steps(shared, &mut plan).await;
            Some(plan)
        }
        None => None,
    };
    Ok(ThreadBacklogResult { backlog })
}

pub(crate) async fn save(
    shared: &EngineShared,
    params: ThreadBacklogSaveParams,
) -> Result<Backlog, EngineError> {
    let thread = shared.store.get_thread(&params.thread_id).await?;
    let project = shared.store.get_project(&thread.project_id).await?;
    let repos: Vec<String> = shared
        .store
        .list_repositories(&project.workspace_id)
        .await?
        .into_iter()
        .filter(|repo| project.repo_ids.contains(&repo.id))
        .map(|repo| repo.name)
        .collect();
    for item in &params.items {
        if item.title.trim().is_empty() {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' no tiene título",
                item.key
            )));
        }
        if let Some(zone) = item.zones.iter().find(|zone| !repos.contains(&zone.repo)) {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' toca '{}', que no es un repo del proyecto",
                item.key, zone.repo
            )));
        }
        if let Some(feature_id) = &item.feature_id
            && !thread.feature_ids.contains(feature_id)
        {
            return Err(EngineError::InvalidInput(format!(
                "la task '{}' apunta a una task de otra sesión",
                item.key
            )));
        }
    }
    let entries: Vec<BacklogEntry> = params
        .items
        .iter()
        .map(|item| entry(item, WorkState::Pending))
        .collect();
    validate_backlog(&entries).map_err(|err| EngineError::InvalidInput(err.to_string()))?;

    // An edit by hand keeps the stages and answers the questions.
    let mut notes = match shared
        .store
        .latest_thread_backlog(&params.thread_id)
        .await?
    {
        Some(record) => serde_json::from_str::<Notes>(&record.notes_json)?,
        None => Notes::default(),
    };
    notes.questions.clear();
    notes.edit = None;
    store_version(shared, &params.thread_id, &params.items, &notes).await
}

pub(crate) async fn store_version(
    shared: &EngineShared,
    thread_id: &str,
    items: &[BacklogItem],
    notes: &Notes,
) -> Result<Backlog, EngineError> {
    let _gate = shared.lifecycle_gate(thread_id).await;
    store_version_locked(shared, thread_id, items, notes).await
}

/// `store_version` for a caller that already holds the lifecycle gate.
async fn store_version_locked(
    shared: &EngineShared,
    thread_id: &str,
    items: &[BacklogItem],
    notes: &Notes,
) -> Result<Backlog, EngineError> {
    let mut items = items.to_vec();
    if let Some(confirmed) = latest_confirmed(shared, thread_id).await? {
        for item in confirmed
            .items
            .into_iter()
            .filter(|item| item.feature_id.is_some())
        {
            if let Some(position) = items.iter().position(|entry| entry.key == item.key) {
                items[position] = item;
            } else {
                items.push(item);
            }
        }
    }
    let entries: Vec<_> = items
        .iter()
        .map(|item| entry(item, WorkState::Pending))
        .collect();
    validate_backlog(&entries).map_err(|err| EngineError::InvalidInput(err.to_string()))?;
    let items_json = shared.redactor.redact(&serde_json::to_string(&items)?);
    let notes_json = shared.redactor.redact(&serde_json::to_string(notes)?);
    let record = shared
        .store
        .save_thread_backlog(thread_id, &items_json, &notes_json)
        .await?;
    let branch = shared.store.thread_integration_branch(thread_id).await?;
    let mut plan = backlog(record, branch)?;
    fill_steps(shared, &mut plan).await;
    Ok(plan)
}

/// Adds the steps of the workflow the plan runs, with who runs each one, so
/// the user sees them before confirming and can edit their rules, and still
/// sees them once it is confirmed (editing is refused then). The plan's
/// exceptions replace the project's agent and model. An unreadable project
/// workflow leaves the list empty.
async fn fill_steps(shared: &EngineShared, plan: &mut Backlog) {
    let Ok(thread) = shared.store.get_thread(&plan.thread_id).await else {
        return;
    };
    if let Ok(team) = crate::team_workflow::load_for_project(shared, &thread.project_id).await {
        plan.team = team.plan_agents(&plan.team_advice);
    }
    let route = plan.route.unwrap_or(protocol::WorkflowRoute::Full);
    let advice = &plan.advice;
    plan.workflow_steps =
        crate::workflow_proposal::runnable_steps(shared, &thread.project_id, route)
            .await
            .into_iter()
            .map(|step| {
                let exception = advice
                    .iter()
                    .find(|advice| advice.step == step.id && !advice.provider.is_empty());
                let (provider, model) = match exception {
                    Some(advice) => (advice.provider.clone(), advice.model.clone()),
                    None => (step.provider, step.model),
                };
                protocol::PlanStepInfo {
                    id: step.id,
                    agent: step.agent,
                    provider,
                    model,
                    rules: step.rules,
                    responsibility: step.responsibility,
                }
            })
            .collect();
}

/// The latest version of an unconfirmed plan, as the user was looking at it.
async fn editable_plan(
    shared: &EngineShared,
    thread_id: &str,
    version: u32,
) -> Result<(Vec<BacklogItem>, Notes), EngineError> {
    if shared.proposals.state(thread_id).0 {
        return Err(EngineError::InvalidState(
            "el orquestador está preparando una versión nueva".to_owned(),
        ));
    }
    let Some(record) = shared.store.latest_thread_backlog(thread_id).await? else {
        return Err(EngineError::NotFound(
            "la sesión no tiene backlog".to_owned(),
        ));
    };
    if u32::try_from(record.version).ok() != Some(version) {
        return Err(EngineError::BriefVersionStale(format!(
            "la versión {version} del backlog ya no es la última"
        )));
    }
    if record.approved_at.is_some() {
        return Err(EngineError::FeatureNotReady(
            "el plan ya está confirmado".to_owned(),
        ));
    }
    let items: Vec<BacklogItem> = serde_json::from_str(&record.items_json)?;
    let notes: Notes = serde_json::from_str(&record.notes_json)?;
    Ok((items, notes))
}

/// Replaces the classification of the request. Choosing one task merges the
/// tasks into one; choosing a set drops the stages. Stages cannot be invented.
pub(crate) async fn classify(
    shared: &EngineShared,
    params: ThreadPlanClassifyParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (mut items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    let from = kind_of(&items, &notes.stages, notes.kind);
    if from == params.kind {
        return Err(EngineError::InvalidInput(
            "el pedido ya tiene esa clasificación".to_owned(),
        ));
    }
    if items.iter().any(|item| item.feature_id.is_some()) {
        return Err(EngineError::InvalidInput(
            "hay tasks ya creadas: no se puede cambiar la clasificación".to_owned(),
        ));
    }
    match params.kind {
        protocol::BacklogKind::Stages => {
            return Err(EngineError::InvalidInput(
                "las etapas las propone el orquestador".to_owned(),
            ));
        }
        protocol::BacklogKind::Task => {
            items = vec![merge_items(&items)];
            notes.stages.clear();
            notes.kind = None;
        }
        protocol::BacklogKind::Set => {
            notes.stages.clear();
            for item in &mut items {
                item.stage = None;
            }
            notes.kind = Some(protocol::BacklogKind::Set);
        }
    }
    notes.questions.clear();
    notes.edit = Some(protocol::PlanEdit::Classified {
        from,
        to: params.kind,
    });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Replaces the agent and model of one step of the workflow for this plan.
/// Choosing what the project workflow already has removes the exception.
pub(crate) async fn advise(
    shared: &EngineShared,
    params: ThreadPlanAdviseParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    if shared.providers.get(&params.provider).is_none() {
        return Err(EngineError::InvalidInput(format!(
            "'{}' no es un proveedor conocido",
            params.provider
        )));
    }
    let model = params.model.filter(|model| !model.trim().is_empty());
    let thread = shared.store.get_thread(thread_id).await?;
    let route = notes.route.unwrap_or(protocol::WorkflowRoute::Full);
    let steps = crate::workflow_proposal::runnable_steps(shared, &thread.project_id, route).await;
    let Some(step) = steps.iter().find(|step| step.id == params.step) else {
        return Err(EngineError::InvalidInput(format!(
            "el workflow no tiene el paso '{}'",
            params.step
        )));
    };
    let same_as_project = step.provider == params.provider && step.model == model;
    let (note, rules) = notes
        .advice
        .iter()
        .find(|advice| advice.step == params.step)
        .map(|advice| (advice.note.clone(), advice.rules.clone()))
        .unwrap_or_default();
    notes.advice.retain(|advice| advice.step != params.step);
    if !same_as_project || !rules.is_empty() {
        notes.advice.push(protocol::StepAdvice {
            step: params.step.clone(),
            agent: step.agent.clone(),
            provider: params.provider.clone(),
            model: model.clone(),
            note,
            rules,
        });
    }
    notes.edit = Some(protocol::PlanEdit::Advised {
        step: params.step,
        provider: params.provider,
        model,
    });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Rewrites the rules of one step for this plan only. Empty rules go back to
/// the ones of the project workflow.
pub(crate) async fn set_rules(
    shared: &EngineShared,
    params: protocol::ThreadPlanRulesParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    let thread = shared.store.get_thread(thread_id).await?;
    let route = notes.route.unwrap_or(protocol::WorkflowRoute::Full);
    let steps = crate::workflow_proposal::runnable_steps(shared, &thread.project_id, route).await;
    let Some(step) = steps.iter().find(|step| step.id == params.step) else {
        return Err(EngineError::InvalidInput(format!(
            "el workflow no tiene el paso '{}'",
            params.step
        )));
    };
    if params.rules.len() > crate::workflow_model::MAX_STEP_RULES
        || params
            .rules
            .iter()
            .any(|rule| rule.chars().count() > crate::workflow_model::MAX_STEP_RULE_CHARS)
    {
        return Err(EngineError::InvalidInput(
            "las reglas del paso son demasiadas o demasiado largas".to_owned(),
        ));
    }
    let rules = crate::workflow_proposal::clean_rules(&params.rules);
    let existing = notes
        .advice
        .iter()
        .position(|advice| advice.step == params.step);
    match existing {
        Some(position) => notes.advice[position].rules.clone_from(&rules),
        None if !rules.is_empty() => notes.advice.push(protocol::StepAdvice {
            step: step.id.clone(),
            agent: step.agent.clone(),
            provider: step.provider.clone(),
            model: step.model.clone(),
            note: String::new(),
            rules,
        }),
        None => {}
    }
    // An exception that no longer differs from the project is not one.
    notes.advice.retain(|advice| {
        !advice.rules.is_empty()
            || steps.iter().any(|step| {
                step.id == advice.step
                    && (step.provider != advice.provider || step.model != advice.model)
            })
    });
    notes.edit = Some(protocol::PlanEdit::Ruled { step: params.step });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Changes the models or rules of one agent of the team for this session.
/// No models and no rules go back to what the agent and the project say.
pub(crate) async fn set_agent(
    shared: &EngineShared,
    params: protocol::ThreadPlanAgentParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    let thread = shared.store.get_thread(thread_id).await?;
    let team = crate::team_workflow::load_for_project(shared, &thread.project_id).await?;
    let Some(agent) = team.agents.iter().find(|agent| agent.id == params.agent_id) else {
        return Err(EngineError::InvalidInput(
            "ese agente no es del equipo".to_owned(),
        ));
    };
    if params.model_chain.len() > store::MAX_MODEL_CHAIN {
        return Err(EngineError::InvalidInput(format!(
            "un agente usa como mucho {} modelos",
            store::MAX_MODEL_CHAIN
        )));
    }
    if let Some(unknown) = params
        .model_chain
        .iter()
        .find(|model| shared.providers.get(&model.provider_id).is_none())
    {
        return Err(EngineError::InvalidInput(format!(
            "'{}' no es un proveedor conocido",
            unknown.provider_id
        )));
    }
    if params.rules.len() > crate::workflow_model::MAX_STEP_RULES
        || params
            .rules
            .iter()
            .any(|rule| rule.chars().count() > crate::workflow_model::MAX_STEP_RULE_CHARS)
    {
        return Err(EngineError::InvalidInput(
            "las reglas son demasiadas o demasiado largas".to_owned(),
        ));
    }
    let rules = crate::workflow_proposal::clean_rules(&params.rules);
    let model_chain: Vec<protocol::ModelRef> = params
        .model_chain
        .into_iter()
        .map(|model| protocol::ModelRef {
            model_id: model.model_id.filter(|id| !id.trim().is_empty()),
            ..model
        })
        .collect();
    // The agent's own models are not a change.
    let own = team.chain(agent, &[]);
    let model_chain = if model_chain == own {
        Vec::new()
    } else {
        model_chain
    };
    notes
        .team_advice
        .retain(|advice| advice.agent_id != params.agent_id);
    if !model_chain.is_empty() || !rules.is_empty() {
        notes.team_advice.push(protocol::AgentAdvice {
            agent_id: params.agent_id.clone(),
            model_chain,
            rules,
        });
    }
    notes.edit = Some(protocol::PlanEdit::AgentChanged {
        agent_id: params.agent_id,
    });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Gives a task that has not started to another dev of the team.
pub(crate) async fn assign(
    shared: &EngineShared,
    params: protocol::ThreadPlanAssignParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (mut items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    let thread = shared.store.get_thread(thread_id).await?;
    let team = crate::team_workflow::load_for_project(shared, &thread.project_id).await?;
    // A plan with seats gives its tasks to a seat; an older one, to a dev.
    let known = if notes.seats.is_empty() {
        team.devs().any(|dev| dev.id == params.assignee)
    } else {
        notes.seats.iter().any(|seat| seat.id == params.assignee)
    };
    if !known {
        return Err(EngineError::InvalidInput(
            "las tasks se asignan a alguien del equipo de este plan".to_owned(),
        ));
    }
    let Some(item) = items.iter_mut().find(|item| item.key == params.key) else {
        return Err(EngineError::InvalidInput(format!(
            "el plan no tiene la task '{}'",
            params.key
        )));
    };
    if item.feature_id.is_some() {
        return Err(EngineError::InvalidInput(
            "la task ya empezó: no se puede reasignar".to_owned(),
        ));
    }
    item.assignee = Some(params.assignee.clone());
    notes.edit = Some(protocol::PlanEdit::Assigned {
        key: params.key,
        assignee: params.assignee,
    });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Changes how the tasks of a plan that is not confirmed reach the user.
pub(crate) async fn set_delivery(
    shared: &EngineShared,
    params: protocol::ThreadPlanDeliveryParams,
) -> Result<Backlog, EngineError> {
    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    if items.iter().any(|item| item.feature_id.is_some()) {
        return Err(EngineError::InvalidInput(
            "ya empezaron tasks de este plan: la entrega no cambia".to_owned(),
        ));
    }
    notes.delivery = Some(params.delivery);
    notes.edit = Some(protocol::PlanEdit::Delivery {
        delivery: params.delivery,
    });
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Changes who works on a plan that has not started: one more dev, one less,
/// or other models for one seat.
pub(crate) async fn set_seat(
    shared: &EngineShared,
    params: protocol::ThreadPlanSeatParams,
) -> Result<Backlog, EngineError> {
    use crate::team_workflow::{MAX_DEV_SEATS, assign_seats, label_seats, next_dev_seat_id};
    use protocol::{PlanEdit, SeatChange, TeamRole};

    let thread_id = params.thread_id.as_str();
    let _gate = shared.lifecycle_gate(thread_id).await;
    let (mut items, mut notes) = editable_plan(shared, thread_id, params.version).await?;
    if items.iter().any(|item| item.feature_id.is_some()) {
        return Err(EngineError::InvalidInput(
            "ya empezaron tasks de este plan: el equipo no cambia".to_owned(),
        ));
    }
    if notes.seats.is_empty() {
        return Err(EngineError::InvalidInput(
            "este plan es de antes de los puestos: cambiá el equipo en Equipo".to_owned(),
        ));
    }
    let thread = shared.store.get_thread(thread_id).await?;
    let team = crate::team_workflow::load_for_project(shared, &thread.project_id).await?;
    let devs = notes
        .seats
        .iter()
        .filter(|seat| seat.role == TeamRole::Dev)
        .count();
    let label_of = |seats: &[protocol::PlanSeat], id: &str| {
        seats
            .iter()
            .find(|seat| seat.id == id)
            .map(|seat| seat.label.clone())
    };
    let edit = match params.change {
        SeatChange::Add { agent_id } => {
            if !team.devs().any(|dev| dev.id == agent_id) {
                return Err(EngineError::InvalidInput(
                    "solo se suman devs del equipo".to_owned(),
                ));
            }
            if devs >= MAX_DEV_SEATS {
                return Err(EngineError::InvalidInput(format!(
                    "un plan tiene hasta {MAX_DEV_SEATS} devs"
                )));
            }
            let id = next_dev_seat_id(&notes.seats);
            notes.seats.push(protocol::PlanSeat {
                id: id.clone(),
                agent_id,
                role: TeamRole::Dev,
                label: String::new(),
                model_chain: Vec::new(),
            });
            label_seats(&mut notes.seats, &team);
            PlanEdit::SeatAdded {
                label: label_of(&notes.seats, &id).unwrap_or(id),
            }
        }
        SeatChange::Remove { seat_id } => {
            let Some(seat) = notes.seats.iter().find(|seat| seat.id == seat_id) else {
                return Err(EngineError::InvalidInput(
                    "el plan no tiene ese puesto".to_owned(),
                ));
            };
            if seat.role != TeamRole::Dev || devs <= 1 {
                return Err(EngineError::InvalidInput(
                    "el plan necesita al Tech Lead y al menos un dev".to_owned(),
                ));
            }
            let label = seat.label.clone();
            notes.seats.retain(|seat| seat.id != seat_id);
            label_seats(&mut notes.seats, &team);
            for item in &mut items {
                if item.assignee.as_deref() == Some(seat_id.as_str()) {
                    item.assignee = None;
                }
            }
            assign_seats(&mut items, &notes.seats);
            PlanEdit::SeatRemoved { label }
        }
        SeatChange::Models {
            seat_id,
            model_chain,
        } => {
            let Some(seat) = notes.seats.iter_mut().find(|seat| seat.id == seat_id) else {
                return Err(EngineError::InvalidInput(
                    "el plan no tiene ese puesto".to_owned(),
                ));
            };
            seat.model_chain = model_chain;
            PlanEdit::SeatModels {
                label: seat.label.clone(),
            }
        }
    };
    notes.edit = Some(edit);
    store_version_locked(shared, thread_id, &items, &notes).await
}

/// Makes the plan again for another level: a medium request is planned by the
/// Tech Lead alone, a large one by the Coordinator and the Tech Lead.
pub(crate) async fn set_level(
    shared: &EngineShared,
    params: protocol::ThreadPlanLevelParams,
) -> Result<(), EngineError> {
    let thread_id = params.thread_id.as_str();
    let (items, notes) = {
        let _gate = shared.lifecycle_gate(thread_id).await;
        editable_plan(shared, thread_id, params.version).await?
    };
    if items.iter().any(|item| item.feature_id.is_some()) {
        return Err(EngineError::InvalidInput(
            "ya empezaron tasks de este plan: el nivel no cambia".to_owned(),
        ));
    }
    if notes.level == Some(params.level) {
        return Ok(());
    }
    crate::orchestrator::replan(shared, thread_id, params.level).await
}

/// The tasks of a set as one: what each one asks for, added together.
fn merge_items(items: &[BacklogItem]) -> BacklogItem {
    let mut merged = items[0].clone();
    for item in &items[1..] {
        merged.summary = format!("{} {}", merged.summary, item.summary)
            .trim()
            .to_owned();
        for criterion in &item.criteria {
            if !merged.criteria.contains(criterion) {
                merged.criteria.push(criterion.clone());
            }
        }
        for zone in &item.zones {
            match merged.zones.iter_mut().find(|own| own.repo == zone.repo) {
                // An empty list of paths is the whole repository.
                Some(own) if own.paths.is_empty() || zone.paths.is_empty() => own.paths.clear(),
                Some(own) => {
                    for path in &zone.paths {
                        if !own.paths.contains(path) {
                            own.paths.push(path.clone());
                        }
                    }
                }
                None => merged.zones.push(zone.clone()),
            }
        }
        if size_weight(item.size) > size_weight(merged.size) {
            merged.size = item.size;
        }
    }
    merged.depends_on.clear();
    merged.stage = None;
    merged
}

fn size_weight(size: TaskSizeInfo) -> u8 {
    match size {
        TaskSizeInfo::Small => 1,
        TaskSizeInfo::Normal => 2,
        TaskSizeInfo::Delicate => 3,
    }
}

pub(crate) async fn versions(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<ThreadBacklogVersionsResult, EngineError> {
    let branch = shared.store.thread_integration_branch(thread_id).await?;
    // Read before the versions: a proposal that ends in between is not missed.
    let (running, error) = shared.proposals.state(thread_id);
    let mut versions: Vec<Backlog> = shared
        .store
        .list_thread_backlogs(thread_id)
        .await?
        .into_iter()
        .map(|record| backlog(record, branch.clone()))
        .collect::<Result<_, _>>()?;
    // The chat shows the plan from here: the version to confirm needs its steps.
    if let Some(latest) = versions.last_mut() {
        fill_steps(shared, latest).await;
    }
    Ok(ThreadBacklogVersionsResult {
        versions,
        running,
        error,
    })
}

pub(crate) async fn latest_confirmed(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<Option<Backlog>, EngineError> {
    let branch = shared.store.thread_integration_branch(thread_id).await?;
    shared
        .store
        .latest_confirmed_backlog(thread_id)
        .await?
        .map(|record| backlog(record, branch))
        .transpose()
}

pub(crate) async fn approve(
    shared: &EngineShared,
    thread_id: &str,
    version: u32,
) -> Result<Backlog, EngineError> {
    let _gate = shared.lifecycle_gate(thread_id).await;
    let Some(mut current) = get(shared, thread_id).await?.backlog else {
        return Err(EngineError::NotFound(
            "la sesión no tiene backlog".to_owned(),
        ));
    };
    if current.version != version {
        return Err(EngineError::BriefVersionStale(format!(
            "la versión {version} del backlog ya no es la última"
        )));
    }
    if current.approved_at.is_some() {
        return Ok(current);
    }
    if !current.questions.is_empty() {
        return Err(EngineError::FeatureNotReady(
            "respondé las preguntas antes de confirmar".to_owned(),
        ));
    }
    if current.phase != protocol::BacklogPhase::Tasks {
        return advance(shared, thread_id, current).await;
    }
    let stage = current_stage(&current.stages, &current.items);
    if let Some(previous) = latest_confirmed(shared, thread_id).await? {
        let pending = current.items.iter().any(|item| item.feature_id.is_none());
        let advances = pending
            && if current.stages.is_empty() {
                !previous.stages.is_empty()
            } else {
                stage.is_some()
                    && previous.items.iter().any(|item| {
                        item.feature_id.is_some()
                            && !in_stage(item, &current.stages, stage.as_deref())
                    })
            };
        if advances {
            let _integration = shared
                .lifecycle_gate(&format!("integrate:{thread_id}"))
                .await;
            if crate::stage_delivery::get(shared, thread_id)
                .await?
                .approved_at
                .is_none()
            {
                return Err(EngineError::FeatureNotReady(
                    "entregá la etapa anterior antes de confirmar la siguiente".to_owned(),
                ));
            }
        }
    }
    let features_plan = current.understanding.clone();
    // Not started, a task shows the step it will start with.
    let first_step = current
        .workflow_steps
        .first()
        .map_or_else(|| FIRST_STEP.to_owned(), |step| step.id.clone());
    for position in 0..current.items.len() {
        let item = &current.items[position];
        if item.feature_id.is_some() || !in_stage(item, &current.stages, stage.as_deref()) {
            continue;
        }
        let feature_id =
            create_task(shared, thread_id, item, features_plan.as_ref(), &first_step).await?;
        current.items[position].feature_id = Some(feature_id);
        // Recorded one by one: a retry after a failure does not create them twice.
        record(shared, &current, false).await?;
    }
    record(shared, &current, true).await?;
    get(shared, thread_id)
        .await?
        .backlog
        .ok_or_else(|| EngineError::NotFound("la sesión no tiene backlog".to_owned()))
}

/// Confirms the step the plan is in: what was understood, then the workflow.
/// The caller starts the orchestrator on the next one.
async fn advance(
    shared: &EngineShared,
    thread_id: &str,
    current: Backlog,
) -> Result<Backlog, EngineError> {
    if shared.proposals.state(thread_id).0 {
        return Err(EngineError::InvalidState(
            "el orquestador está preparando una versión nueva".to_owned(),
        ));
    }
    let next = match current.phase {
        protocol::BacklogPhase::Understanding => protocol::BacklogPhase::Workflow,
        _ => protocol::BacklogPhase::Tasks,
    };
    let notes = Notes {
        summary: current.summary,
        questions: Vec::new(),
        stages: Vec::new(),
        advice: current.advice,
        route: current.route,
        route_reason: current.route_reason,
        phase: next,
        understanding: current.understanding,
        kind: None,
        edit: None,
        team_advice: current.team_advice,
        delivery: Some(current.delivery),
        delivery_reason: current.delivery_reason,
        level: current.level,
        team_reason: current.team_reason,
        seats: current.seats,
    };
    store_version_locked(shared, thread_id, &[], &notes).await
}

async fn record(
    shared: &EngineShared,
    backlog: &Backlog,
    approved: bool,
) -> Result<(), EngineError> {
    let items_json = shared
        .redactor
        .redact(&serde_json::to_string(&backlog.items)?);
    shared
        .store
        .record_thread_backlog_tasks(
            &backlog.thread_id,
            i64::from(backlog.version),
            &items_json,
            approved,
        )
        .await?;
    Ok(())
}

/// The first stage that still has tasks to create.
fn current_stage(stages: &[BacklogStage], items: &[BacklogItem]) -> Option<String> {
    stages
        .iter()
        .find(|stage| {
            items
                .iter()
                .any(|item| item.feature_id.is_none() && in_stage(item, stages, Some(&stage.name)))
        })
        .map(|stage| stage.name.clone())
}

/// Without stages everything is one; a task without a stage belongs to the first.
fn in_stage(item: &BacklogItem, stages: &[BacklogStage], stage: Option<&str>) -> bool {
    match stages.first() {
        None => true,
        Some(first) => stage == Some(item.stage.as_deref().unwrap_or(&first.name)),
    }
}

/// The step a task shows before it starts when the plan lists none.
pub(crate) const FIRST_STEP: &str = "architect";

/// The step the tasks of a plan on `route` start with in the project of `thread_id`.
pub(crate) async fn first_step(
    shared: &EngineShared,
    thread_id: &str,
    route: Option<protocol::WorkflowRoute>,
) -> String {
    let Ok(thread) = shared.store.get_thread(thread_id).await else {
        return FIRST_STEP.to_owned();
    };
    crate::workflow_proposal::runnable_steps(
        shared,
        &thread.project_id,
        route.unwrap_or(protocol::WorkflowRoute::Full),
    )
    .await
    .first()
    .map_or_else(|| FIRST_STEP.to_owned(), |step| step.id.clone())
}

/// A task of the session with its brief already approved: confirming the backlog
/// approved it. It waits in "Por hacer" for someone to start it, at the first
/// step of its workflow.
pub(crate) async fn create_task(
    shared: &EngineShared,
    thread_id: &str,
    item: &BacklogItem,
    features_plan: Option<&Understanding>,
    first_step: &str,
) -> Result<String, EngineError> {
    let brief = serde_json::to_string(&brief_of(item, features_plan))?;
    let (feature, _) = shared
        .store
        .create_planned_feature_in(
            TaskTarget::Thread(thread_id),
            &item.title,
            &item.summary,
            first_step,
            crate::engine_handle::now_epoch_ms(),
            &shared.redactor.redact(&brief),
        )
        .await?;
    shared
        .events
        .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
            &feature,
        )));
    Ok(feature.id)
}

/// The brief of a task of a plan, written from the plan the user confirmed.
/// It carries the Features Plan and the steps for the
/// developer, so the agents of the task work on what was confirmed.
fn brief_of(item: &BacklogItem, features_plan: Option<&Understanding>) -> Brief {
    let criteria = if item.criteria.is_empty() {
        std::slice::from_ref(&item.title)
    } else {
        &item.criteria
    };
    Brief {
        affected_repos: item
            .zones
            .iter()
            .map(|zone| BriefAffectedRepo {
                repo: zone.repo.clone(),
                reason: item.summary.clone(),
                changes: if zone.paths.is_empty() {
                    vec![item.title.clone()]
                } else {
                    zone.paths.clone()
                },
            })
            .collect(),
        summary: item.summary.clone(),
        use_cases: vec![BriefUseCase {
            title: item.title.clone(),
            description: item.summary.clone(),
            edge_case: false,
        }],
        acceptance_criteria: criteria
            .iter()
            .enumerate()
            .map(|(index, statement)| BriefAcceptanceCriterion {
                id: format!("AC-{}", index + 1),
                statement: statement.clone(),
                verification: VerificationMethod::Integration,
            })
            .collect(),
        questions: Vec::new(),
        suggested_template: None,
        // The confirmation covers them whatever their size.
        suggested_size: None,
        size_reason: None,
        scope_risks: None,
        features_plan: features_plan.cloned(),
        developer_plan: item.developer_plan.clone(),
    }
}

pub(crate) async fn waves(
    shared: &EngineShared,
    thread_id: &str,
) -> Result<ThreadWavesResult, EngineError> {
    let Some(current) = get(shared, thread_id).await?.backlog else {
        return Ok(ThreadWavesResult::default());
    };
    let mut entries = Vec::with_capacity(current.items.len());
    for item in &current.items {
        let state = match &item.feature_id {
            Some(feature_id) => state_of(&shared.store.get_feature(feature_id).await?.status)?,
            None => WorkState::Pending,
        };
        entries.push(entry(item, state));
    }
    let plan = plan_waves(&entries).map_err(|err| EngineError::InvalidState(err.to_string()))?;
    let (tasks, _, decisions) = crate::backlog_run::scheduled_tasks(shared, thread_id).await?;
    let queued = kern_core::schedule(&tasks, shared.work_queue.limits().agents, decisions)
        .queued
        .into_iter()
        .map(|(key, reason)| protocol::QueuedTask {
            key,
            reason: reason.as_str().to_owned(),
        })
        .collect();
    Ok(ThreadWavesResult {
        queued,
        waves: plan.waves,
        critical_path: plan.critical_path,
        held: plan.held,
    })
}

pub(crate) fn state_of(status: &str) -> Result<WorkState, EngineError> {
    let status = FeatureStatus::from_str(status)
        .map_err(|err| EngineError::InvalidState(err.to_string()))?;
    Ok(match status {
        FeatureStatus::Completed => WorkState::Done,
        FeatureStatus::Blocked | FeatureStatus::Failed | FeatureStatus::Cancelled => {
            WorkState::Blocked
        }
        _ => WorkState::Pending,
    })
}

pub(crate) fn entry(item: &BacklogItem, state: WorkState) -> BacklogEntry {
    BacklogEntry {
        key: item.key.clone(),
        depends_on: item.depends_on.clone(),
        zones: item
            .zones
            .iter()
            .map(|zone| Zone {
                repo: zone.repo.clone(),
                paths: zone.paths.clone(),
            })
            .collect(),
        weight: match item.size {
            TaskSizeInfo::Small => 1,
            TaskSizeInfo::Normal => 2,
            TaskSizeInfo::Delicate => 3,
        },
        state,
    }
}

fn backlog(record: BacklogRecord, branch: Option<String>) -> Result<Backlog, EngineError> {
    let notes: Notes = serde_json::from_str(&record.notes_json)?;
    let items: Vec<BacklogItem> = serde_json::from_str(&record.items_json)?;
    Ok(Backlog {
        kind: kind_of(&items, &notes.stages, notes.kind),
        advice: notes.advice,
        workflow_steps: Vec::new(),
        route: notes.route,
        route_reason: notes.route_reason,
        phase: notes.phase,
        understanding: notes.understanding,
        edit: notes.edit,
        team_advice: notes.team_advice,
        team: Vec::new(),
        delivery: notes.delivery.unwrap_or_default(),
        delivery_reason: notes.delivery_reason,
        level: notes.level,
        team_reason: notes.team_reason,
        seats: notes.seats,
        summary: notes.summary,
        questions: notes.questions,
        stages: notes.stages,
        thread_id: record.thread_id,
        version: u32::try_from(record.version).unwrap_or(u32::MAX),
        items,
        created_at: record.created_at,
        approved_at: record.approved_at,
        integration_branch: branch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::BacklogZone;

    fn item(key: &str, paths: &[&str], size: TaskSizeInfo) -> BacklogItem {
        BacklogItem {
            key: key.to_owned(),
            title: format!("Task {key}"),
            summary: format!("Does {key}."),
            criteria: vec!["Works".to_owned(), format!("{key} works")],
            zones: vec![BacklogZone {
                repo: "app".to_owned(),
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            }],
            depends_on: if key == "b" {
                vec!["a".to_owned()]
            } else {
                vec![]
            },
            size,
            stage: Some("one".to_owned()),
            feature_id: None,
            developer_plan: Vec::new(),
            assignee: None,
        }
    }

    #[test]
    fn merging_a_set_keeps_what_every_task_asks_for() {
        let merged = merge_items(&[
            item("a", &["src"], TaskSizeInfo::Small),
            item("b", &["docs"], TaskSizeInfo::Delicate),
        ]);
        assert_eq!(merged.key, "a");
        assert_eq!(merged.summary, "Does a. Does b.");
        assert_eq!(merged.criteria, ["Works", "a works", "b works"]);
        assert_eq!(merged.zones.len(), 1);
        assert_eq!(merged.zones[0].paths, ["src", "docs"]);
        assert_eq!(merged.size, TaskSizeInfo::Delicate);
        assert!(merged.depends_on.is_empty());
        assert!(merged.stage.is_none());
    }

    #[test]
    fn a_whole_repository_zone_wins_when_merging() {
        let merged = merge_items(&[
            item("a", &["src"], TaskSizeInfo::Normal),
            item("b", &[], TaskSizeInfo::Normal),
        ]);
        assert!(merged.zones[0].paths.is_empty());
    }

    #[test]
    fn the_chosen_classification_beats_the_one_the_tasks_imply() {
        let one = [item("a", &[], TaskSizeInfo::Normal)];
        assert_eq!(kind_of(&one, &[], None), protocol::BacklogKind::Task);
        assert_eq!(
            kind_of(&one, &[], Some(protocol::BacklogKind::Set)),
            protocol::BacklogKind::Set
        );
    }
}
