//! The read-only agent that proposes the backlog of a session. It only proposes
//! content: Kern checks it, splits what is too big and keeps what already exists.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agents::{AgentEvent, AgentProvider, PermissionMode, SessionRequest, TurnInput};
use git::{CheckoutSnapshot, GitCli};
use kern_core::{EnvPolicy, WorkState, validate_backlog};
use protocol::{
    Backlog, BacklogItem, BacklogPhase, BacklogStage, PlanLevel, Understanding, WorkflowRoute,
};
use serde::Deserialize;
use serde_json::{Value, json};
use store::Repository;

use crate::builtin_templates::PROMPT_ORCHESTRATOR_MD;
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;
use crate::thread_backlog::{self, Notes};
use crate::workflow_proposal::{
    CheckedWorkflow, RawWorkflow, UsableProviders, WorkflowStep, check_workflow, project_routes,
    usable_providers,
};

/// In-progress work and the last failure for each session. After a restart the
/// user can request it again.
#[derive(Clone, Default)]
pub(crate) struct SessionJobs {
    states: Arc<Mutex<HashMap<String, Option<String>>>>,
    running: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
}

impl SessionJobs {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<String>>> {
        self.states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn handles(&self) -> std::sync::MutexGuard<'_, HashMap<String, tokio::task::AbortHandle>> {
        self.running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stops the orchestrator of the session if it is working. Dropping its task
    /// drops the agent session, which ends the agent process.
    pub(crate) fn cancel(&self, thread_id: &str) {
        if let Some(handle) = self.handles().remove(thread_id) {
            handle.abort();
        }
        self.entries().remove(thread_id);
    }

    /// Whether one is running, and why the last one failed.
    pub(crate) fn state(&self, thread_id: &str) -> (bool, Option<String>) {
        match self.entries().get(thread_id) {
            Some(None) => (true, None),
            Some(Some(error)) => (false, Some(error.clone())),
            None => (false, None),
        }
    }

    pub(crate) fn begin(&self, thread_id: &str) -> bool {
        let mut entries = self.entries();
        if matches!(entries.get(thread_id), Some(None)) {
            return false;
        }
        entries.insert(thread_id.to_owned(), None);
        true
    }

    pub(crate) fn end(&self, thread_id: &str, error: Option<String>) {
        match error {
            Some(error) => self.entries().insert(thread_id.to_owned(), Some(error)),
            None => self.entries().remove(thread_id),
        };
    }
}

struct Job {
    thread_id: String,
    workspace_id: String,
    project_id: String,
    repos: Vec<Repository>,
    /// Who plans, in order: each turn reads what the one before wrote.
    turns: Vec<Planner>,
    message: Option<String>,
    team: crate::team_workflow::Team,
    /// The level a new plan is made for. `None` for a change of a plan, or a
    /// plan made before levels.
    level: Option<PlanLevel>,
    /// The user asked to make the plan again for another level.
    replan: bool,
}

/// One planner of the team and what it is asked for.
struct Planner {
    /// Its models: the primary first, then its fallbacks.
    models: Vec<(Arc<dyn AgentProvider>, Option<String>)>,
    /// Who of the team it is, as the agent is told.
    instructions: String,
    ask: Ask,
}

/// What a planning turn is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// A plan made before levels, still in its first step.
    Understanding,
    /// A plan made before levels, choosing its workflow.
    Workflow,
    /// The tasks: after the Coordinator, or a change of a plan.
    Tasks,
    /// The Coordinator of a large request: what is wanted and why this team.
    Coordinator,
    /// The Tech Lead alone, for a medium request: what is wanted and the tasks.
    Plan,
}

impl Ask {
    fn wants_understanding(self) -> bool {
        matches!(self, Ask::Understanding | Ask::Coordinator | Ask::Plan)
    }

    fn wants_tasks(self) -> bool {
        matches!(self, Ask::Tasks | Ask::Plan)
    }

    /// Plans made before levels still choose their route and its exceptions.
    fn chooses_workflow(self) -> bool {
        matches!(self, Ask::Understanding | Ask::Workflow)
    }
}

/// A change of the plan, or a plan from a request whose level the chat did
/// not say.
pub(crate) async fn start(
    shared: &EngineShared,
    thread_id: &str,
    message: Option<String>,
) -> Result<(), EngineError> {
    let job = prepare(shared, thread_id, message, None, false).await?;
    spawn_job(shared.clone(), job);
    Ok(())
}

/// A new plan for the level the chat chose. A plan waiting for the user is
/// changed from the conversation, or made again when the chat chose another
/// level for it.
pub(crate) async fn start_at(
    shared: &EngineShared,
    thread_id: &str,
    level: Option<PlanLevel>,
) -> Result<(), EngineError> {
    let current = thread_backlog::get(shared, thread_id).await?.backlog;
    let replan = match (&current, level) {
        (Some(plan), Some(level)) => {
            plan.approved_at.is_none()
                && plan.level.is_some_and(|own| own != level)
                && plan.items.iter().all(|item| item.feature_id.is_none())
        }
        _ => false,
    };
    let job = prepare(shared, thread_id, None, level, replan).await?;
    spawn_job(shared.clone(), job);
    Ok(())
}

/// The plan made again, from the conversation, for another level.
pub(crate) async fn replan(
    shared: &EngineShared,
    thread_id: &str,
    level: PlanLevel,
) -> Result<(), EngineError> {
    let job = prepare(shared, thread_id, None, Some(level), true).await?;
    spawn_job(shared.clone(), job);
    Ok(())
}

async fn prepare(
    shared: &EngineShared,
    thread_id: &str,
    message: Option<String>,
    level: Option<PlanLevel>,
    replan: bool,
) -> Result<Job, EngineError> {
    let thread = shared.store.get_thread(thread_id).await?;
    let project = shared.store.get_project(&thread.project_id).await?;
    let repos: Vec<Repository> = shared
        .store
        .list_repositories(&project.workspace_id)
        .await?
        .into_iter()
        .filter(|repo| project.repo_ids.contains(&repo.id))
        .collect();
    if repos.is_empty() {
        return Err(EngineError::InvalidInput(
            "agregá un repositorio al proyecto para armar las tasks".to_owned(),
        ));
    }
    // The Coordinator understands the request; the Tech Lead writes the
    // tasks. Each plans with its own model and rules.
    let team = crate::team_workflow::load(shared, &project.workspace_id, Some(&project.id)).await?;
    let current = thread_backlog::get(shared, thread_id).await?.backlog;
    let session = current
        .as_ref()
        .map(|plan| plan.team_advice.clone())
        .unwrap_or_default();
    // A plan made before levels goes on in its own step; a new one, or one
    // made again, is planned whole for its level.
    let phase = phase_of(current.as_ref());
    let fresh = current.is_none() || replan;
    let level = if fresh {
        Some(
            level
                .or(current.as_ref().and_then(|plan| plan.level))
                .unwrap_or(PlanLevel::Medium),
        )
    } else {
        None
    };
    let steps: Vec<(Option<&store::TeamAgentRecord>, Ask)> = match (level, phase) {
        (Some(PlanLevel::Large), _) => vec![
            (team.pm(), Ask::Coordinator),
            (team.tech_lead(), Ask::Tasks),
        ],
        (Some(PlanLevel::Medium), _) => vec![(team.tech_lead(), Ask::Plan)],
        (None, BacklogPhase::Tasks) => vec![(team.tech_lead(), Ask::Tasks)],
        (None, BacklogPhase::Workflow) => vec![(team.pm(), Ask::Workflow)],
        (None, BacklogPhase::Understanding) => vec![(team.pm(), Ask::Understanding)],
    };
    let chat_model = match &thread.chat_id {
        Some(id) => {
            let chat = shared.store.get_chat(id).await?;
            shared
                .providers
                .get(&chat.provider)
                .map(|provider| (provider, chat.model))
        }
        None => None,
    };
    let mut turns = Vec::new();
    for (member, ask) in steps {
        let planned = member.and_then(|member| {
            let models: Vec<_> = team
                .chain(member, &session)
                .into_iter()
                .filter_map(|model| {
                    Some((shared.providers.get(&model.provider_id)?, model.model_id))
                })
                .collect();
            (!models.is_empty()).then(|| (models, team.planner_instructions(member, &session)))
        });
        // A planner without a model of its own, or whose model is not
        // installed, plans with the model of the chat: the Coordinator is
        // the agent the user talks to.
        let (models, instructions) = match (planned, &chat_model) {
            (Some(found), _) => found,
            (None, Some(chat)) => (
                vec![chat.clone()],
                member
                    .map(|member| team.planner_instructions(member, &session))
                    .unwrap_or_default(),
            ),
            (None, None) => (vec![(shared.default_provider()?, None)], String::new()),
        };
        turns.push(Planner {
            models,
            instructions,
            ask,
        });
    }
    if !shared.proposals.begin(thread_id) {
        return Err(EngineError::InvalidState(
            "ya se están armando las tasks de esta sesión".to_owned(),
        ));
    }
    Ok(Job {
        thread_id: thread_id.to_owned(),
        workspace_id: project.workspace_id,
        project_id: project.id,
        repos,
        turns,
        message: message.map(|text| shared.redactor.redact(&text)),
        team,
        level,
        replan,
    })
}

fn spawn_job(shared: EngineShared, job: Job) {
    let jobs = shared.proposals.clone();
    let key = job.thread_id.clone();
    let task = tokio::spawn(async move {
        let thread_id = job.thread_id.clone();
        let proposed = propose(&shared, job).await;
        let error = proposed
            .err()
            .map(|err| shared.redactor.redact(&err.to_string()));
        shared.proposals.end(&thread_id, error);
        // Each step waits for the user: a proposed workflow is confirmed
        // before the tasks are written under it.
        shared
            .events
            .publish(FeatureNotification::ThreadPlanChanged);
    });
    jobs.handles().insert(key, task.abort_handle());
}

/// Stores the new version of the plan. `None` when the request turned out to be
/// one task and went back to the chat of the session.
async fn propose(shared: &EngineShared, job: Job) -> Result<Option<Backlog>, EngineError> {
    let max_criteria = shared
        .store
        .workspace_max_task_criteria(&job.workspace_id)
        .await?;
    let current = thread_backlog::get(shared, &job.thread_id).await?.backlog;
    let conversation = shared
        .store
        .thread_conversation(&job.thread_id)
        .await?
        .map(|text| shared.redactor.redact(&text));
    let repo_names: Vec<String> = job.repos.iter().map(|repo| repo.name.clone()).collect();
    let (project_custom, full_steps, short_steps) = project_routes(shared, &job.project_id).await;
    let usable = usable_providers(shared).await;

    let git_cli = GitCli::new(shared.git_config.clone());
    let mut before = Vec::new();
    for repo in &job.repos {
        let path = PathBuf::from(&repo.path);
        if let Ok(snapshot) = CheckoutSnapshot::capture(&git_cli, &path).await {
            before.push((repo.name.clone(), path, snapshot));
        }
    }
    let briefs: Vec<agents::RepoBrief> = job
        .repos
        .iter()
        .map(|repo| crate::repo_brief(repo, PathBuf::from(&repo.path), Some("read only")))
        .collect();
    let repo_section = shared.redactor.redact(&agents::repo_context(&briefs).await);
    let policy = shared.idle_policy_of_workspace(&job.workspace_id).await;
    // A new plan, or one made again, starts from the conversation alone.
    let base = if job.replan { None } else { current.as_ref() };

    // Each turn reads what the one before understood: the Tech Lead writes
    // the tasks for what the Coordinator understood.
    let mut written: Option<Understanding> = None;
    let mut team_reason: Option<String> = None;
    // Who works on the plan: kept across changes, made anew for a new plan.
    // A medium request has one dev; the Coordinator sizes a large one.
    let mut seats: Vec<protocol::PlanSeat> = match base {
        Some(backlog) if !backlog.seats.is_empty() => backlog.seats.clone(),
        _ if job.level.is_some() => job.team.seats_for(1),
        _ => Vec::new(),
    };
    let mut last: Option<(Ask, Proposal)> = None;
    for planner in &job.turns {
        let ask = planner.ask;
        let prompt = build_prompt(
            &job.repos,
            max_criteria,
            conversation.as_deref(),
            base,
            written.as_ref(),
            job.message.as_deref(),
            &Routes {
                full: &full_steps,
                short: (!project_custom).then_some(short_steps.as_slice()),
                usable: &usable,
            },
            ask,
        )?;
        // Tasks can come from the understanding of a small request too.
        let prompt = if matches!(ask, Ask::Workflow | Ask::Coordinator) {
            prompt
        } else if seats.is_empty() {
            format!("{prompt}{}", job.team.devs_text())
        } else {
            format!("{prompt}{}", job.team.seats_text(&seats))
        };
        // The developer needs the plan of each task spelled out, except in a
        // plan made before levels that is still understanding the request.
        let wants_plan = ask == Ask::Plan
            || (ask == Ask::Tasks
                && (job.level.is_some()
                    || base.is_some_and(|backlog| {
                        backlog.approved_at.is_none() && backlog.understanding.is_some()
                    })));
        let proposal = plan_turn(
            shared,
            &job,
            planner,
            &repo_section,
            policy,
            PlanTurn {
                prompt,
                ask,
                repo_names: &repo_names,
                max_criteria,
                wants_plan,
                switch_on_block: false,
            },
        )
        .await?;
        if let Some(reason) = proposal
            .team_reason
            .as_ref()
            .filter(|reason| !reason.trim().is_empty())
        {
            // The Coordinator explains the team; the Tech Lead only when alone.
            team_reason.get_or_insert_with(|| reason.clone());
        }
        if ask == Ask::Coordinator {
            written.clone_from(&proposal.understanding);
            seats = job
                .team
                .seats_for(proposal.dev_seats.unwrap_or(DEFAULT_LARGE_DEV_SEATS));
        }
        last = Some((ask, proposal));
    }

    for (name, path, snapshot) in &before {
        if let Ok(after) = CheckoutSnapshot::capture(&git_cli, path).await
            && !CheckoutSnapshot::diff(snapshot, &after).is_empty()
        {
            return Err(EngineError::InvalidState(format!(
                "'{name}' cambió mientras trabajaba el orquestador, que es de solo lectura"
            )));
        }
    }

    let Some((ask, mut proposal)) = last else {
        return Err(EngineError::InvalidState(
            "el orquestador no tiene a quién pedirle el plan".to_owned(),
        ));
    };
    // Understanding answers with tasks only for a request that is one small task:
    // that one skips the steps.
    let reached = match ask {
        Ask::Understanding if proposal.tasks.is_empty() => BacklogPhase::Understanding,
        Ask::Workflow => BacklogPhase::Workflow,
        _ => BacklogPhase::Tasks,
    };
    if reached != BacklogPhase::Tasks {
        proposal.tasks.clear();
        proposal.stages.clear();
    }
    split_large(&mut proposal.tasks, max_criteria);
    if seats.is_empty() {
        job.team.assign(&mut proposal.tasks);
    } else {
        crate::team_workflow::assign_seats(&mut proposal.tasks, &seats);
    }
    let items = keep_created(current.as_ref(), proposal.tasks);
    check_graph(&items).map_err(EngineError::InvalidState)?;
    let kind = match (proposal.stages.is_empty(), items.len()) {
        (false, _) => protocol::BacklogKind::Stages,
        (true, 1) => protocol::BacklogKind::Task,
        _ => protocol::BacklogKind::Set,
    };
    let checked = match (job.level, &current, reached, ask) {
        // The level decides the route: the Tech Lead's own plan of each task
        // is enough for a medium request.
        (Some(level), _, _, _) => CheckedWorkflow {
            route: Some(
                match (level, kind, project_custom || short_steps.is_empty()) {
                    (
                        PlanLevel::Medium,
                        protocol::BacklogKind::Task | protocol::BacklogKind::Set,
                        false,
                    ) => WorkflowRoute::Short,
                    _ => WorkflowRoute::Full,
                },
            ),
            reason: None,
            advice: Vec::new(),
        },
        // A plan made before levels proposes its workflow while it understands
        // the request or chooses the workflow. Later versions keep what the
        // user confirmed.
        (None, _, BacklogPhase::Workflow, _)
        | (None, _, BacklogPhase::Tasks, Ask::Understanding) => check_workflow(
            proposal.workflow,
            kind,
            !project_custom,
            &full_steps,
            &short_steps,
            &usable,
        ),
        (None, Some(before), _, _) => CheckedWorkflow {
            // A big request never keeps the short route.
            route: before.route.map(|route| match (route, kind) {
                (WorkflowRoute::Short, protocol::BacklogKind::Stages) => WorkflowRoute::Full,
                (route, _) => route,
            }),
            reason: before.route_reason.clone(),
            advice: before.advice.clone(),
        },
        (None, None, _, _) => CheckedWorkflow::default(),
    };
    let kept_understanding = base.and_then(|backlog| backlog.understanding.clone());
    let kept_summary = base.and_then(|backlog| backlog.summary.clone());
    // Proposing the workflow leaves the confirmed plan as it is. The tasks
    // may adjust it: they are the technical plan, confirmed as a whole.
    let (understanding, summary) = if reached == BacklogPhase::Workflow {
        (kept_understanding, kept_summary)
    } else {
        (
            written.or(proposal.understanding).or(kept_understanding),
            Some(proposal.summary).filter(|text| !text.trim().is_empty()),
        )
    };
    let notes = Notes {
        summary,
        questions: Vec::new(),
        stages: proposal.stages,
        advice: checked.advice,
        route: checked.route,
        route_reason: checked.reason,
        phase: reached,
        understanding,
        kind: None,
        edit: job
            .level
            .filter(|_| job.replan)
            .map(|level| protocol::PlanEdit::Level { level }),
        // What the user changed of the team stays across versions.
        team_advice: current
            .as_ref()
            .map(|backlog| backlog.team_advice.clone())
            .unwrap_or_default(),
        // The Tech Lead chooses the delivery with the tasks; a new plan gives
        // each task its pull request.
        delivery: match (reached, proposal.delivery) {
            (BacklogPhase::Tasks, Some(delivery)) => Some(delivery),
            _ => Some(base.map_or(protocol::DeliveryMode::PerTask, |backlog| backlog.delivery)),
        },
        delivery_reason: match reached {
            BacklogPhase::Tasks if proposal.delivery.is_some() => proposal
                .delivery_reason
                .filter(|reason| !reason.trim().is_empty()),
            _ => base.and_then(|backlog| backlog.delivery_reason.clone()),
        },
        level: job
            .level
            .or_else(|| current.as_ref().and_then(|backlog| backlog.level)),
        team_reason: team_reason.or_else(|| {
            current
                .as_ref()
                .and_then(|backlog| backlog.team_reason.clone())
        }),
        seats,
    };
    // One task is not worth a plan: the agent of the chat does it right there,
    // in the checkout, with no workflow and no board. A change asked for
    // afterwards, or a task split in its own words, still waits for the user.
    let single = current.is_none()
        && job.message.is_none()
        && reached == BacklogPhase::Tasks
        && kind == protocol::BacklogKind::Task;
    if single
        && let Some(chat_id) = shared.store.get_thread(&job.thread_id).await?.chat_id
        && let [item] = items.as_slice()
    {
        shared.events.publish(FeatureNotification::SoloTaskForChat {
            chat_id,
            task: solo_task_text(item),
        });
        return Ok(None);
    }
    let stored = thread_backlog::store_version(shared, &job.thread_id, &items, &notes).await?;
    // Without a chat to do it, one task starts by itself through the workflow.
    if single
        && stored.questions.is_empty()
        && let Err(err) = thread_backlog::approve(shared, &job.thread_id, stored.version).await
    {
        tracing::warn!(
            error = %shared.redactor.redact(&err.to_string()),
            "could not start the single task of a session"
        );
    }
    Ok(Some(stored))
}

/// One planner's turn: its models in order, the next taking over when one
/// cannot run.
async fn plan_turn(
    shared: &EngineShared,
    job: &Job,
    planner: &Planner,
    repo_section: &str,
    policy: agents::IdlePolicy,
    turn: PlanTurn<'_>,
) -> Result<Proposal, EngineError> {
    let working_dir = PathBuf::from(&job.repos[0].path);
    let base_request = SessionRequest {
        role: "orchestrator".to_owned(),
        sandbox_profile: Some(shared.agent_filesystem_profile(&job.repos, &working_dir, &[])?),
        working_dir,
        writable_roots: Vec::new(),
        readable_roots: job.repos.iter().map(|r| PathBuf::from(&r.path)).collect(),
        permission_mode: PermissionMode::ReadOnly,
        env_policy: EnvPolicy::minimal(),
        env_overrides: Default::default(),
        instructions: format!(
            "{PROMPT_ORCHESTRATOR_MD}{}{repo_section}",
            planner.instructions
        ),
        output_schema: Some(proposal_schema(turn.ask)),
        model: None,
        effort: None,
        timeout: agents::DEFAULT_TURN_TIMEOUT,
        redactor: shared.redactor.clone(),
        skills: Vec::new(),
    };
    // The planner goes on with its next model when one cannot run; a model
    // already known to be blocked is skipped while another one is left.
    let now = shared.clock.now_ms();
    let mut order: Vec<_> = planner
        .models
        .iter()
        .filter(|(provider, _)| {
            shared
                .usage_limits
                .blocked_until(provider.id(), now)
                .is_none()
        })
        .cloned()
        .collect();
    if order.is_empty() {
        order = planner.models.iter().take(1).cloned().collect();
    }
    let mut answered = Err(EngineError::InvalidState(
        "el orquestador no tiene un modelo para correr".to_owned(),
    ));
    for (index, (provider, model)) in order.iter().enumerate() {
        let request = SessionRequest {
            model: model.clone(),
            ..base_request.clone()
        };
        let has_next = index + 1 < order.len();
        answered = plan_with(
            shared,
            provider,
            request,
            policy,
            PlanTurn {
                prompt: turn.prompt.clone(),
                switch_on_block: has_next,
                ..turn
            },
        )
        .await;
        let blocked = answered.is_err()
            && shared
                .usage_limits
                .blocked_until(provider.id(), shared.clock.now_ms())
                .is_some();
        if !(blocked && has_next) {
            break;
        }
    }
    answered
}

/// The one task of a request, as the chat agent reads it before doing it.
fn solo_task_text(item: &BacklogItem) -> String {
    let mut text = format!("{}\n{}", item.title, item.summary);
    if !item.criteria.is_empty() {
        text.push_str("\nDone when:");
        for criterion in &item.criteria {
            text.push_str("\n- ");
            text.push_str(criterion);
        }
    }
    let zones: Vec<String> = item
        .zones
        .iter()
        .map(|zone| format!("{}: {}", zone.repo, zone.paths.join(", ")))
        .collect();
    if !zones.is_empty() {
        text.push_str("\nWhere: ");
        text.push_str(&zones.join("; "));
    }
    text
}

/// One plan attempt on one model.
struct PlanTurn<'a> {
    prompt: String,
    ask: Ask,
    repo_names: &'a [String],
    max_criteria: usize,
    wants_plan: bool,
    /// Another model is left: a model that cannot run is recorded as blocked
    /// so the next one takes the plan.
    switch_on_block: bool,
}

/// Opens a session on `provider`, asks for the plan and repairs it once.
async fn plan_with(
    shared: &EngineShared,
    provider: &Arc<dyn AgentProvider>,
    request: SessionRequest,
    policy: agents::IdlePolicy,
    plan: PlanTurn<'_>,
) -> Result<Proposal, EngineError> {
    let PlanTurn {
        prompt,
        ask,
        repo_names,
        max_criteria,
        wants_plan,
        switch_on_block,
    } = plan;
    let session = provider.open_session(request).await?;
    let blocks = BlockOn {
        shared,
        switch: switch_on_block,
    };
    let answered = async {
        let first = turn(Arc::clone(provider), policy, &session, prompt, ask, &blocks).await?;
        match parse(&first, repo_names, ask) {
            Ok(proposal)
                if proposal.fits(max_criteria) && !(wants_plan && proposal.lacks_plan()) =>
            {
                Ok(proposal)
            }
            outcome => {
                let problems = match &outcome {
                    Ok(proposal) if !proposal.fits(max_criteria) => vec![format!(
                        "a task has more than {max_criteria} acceptance criteria: split it"
                    )],
                    Ok(_) => vec!["every task needs a developerPlan with its steps".to_owned()],
                    Err(errors) => errors.clone(),
                };
                let repair = format!(
                    "Fix your answer and return the whole JSON again:\n- {}",
                    problems.join("\n- ")
                );
                let second =
                    turn(Arc::clone(provider), policy, &session, repair, ask, &blocks).await?;
                // A task that is still too big is split below.
                parse(&second, repo_names, ask)
                    .or(outcome)
                    .map_err(|errors| {
                        EngineError::InvalidState(format!(
                            "el orquestador no devolvió un backlog válido: {}",
                            errors.join("; ")
                        ))
                    })
            }
        }
    }
    .await;
    let _ = provider.close(session).await;
    answered
}

/// Where a plan turn records a model that cannot run.
struct BlockOn<'a> {
    shared: &'a EngineShared,
    switch: bool,
}

async fn turn(
    provider: Arc<dyn AgentProvider>,
    policy: agents::IdlePolicy,
    session: &agents::SessionHandle,
    prompt: String,
    ask: Ask,
    blocks: &BlockOn<'_>,
) -> Result<(Option<Value>, String), EngineError> {
    let mut input = TurnInput::new(prompt);
    input.output_schema = Some(proposal_schema(ask));
    let supervision = agents::Supervision::new(ulid::Ulid::generate().to_string(), policy);
    let provider_id = provider.id().to_owned();
    let mut stream = agents::SupervisedTurn::start(provider, session, input, supervision).await?;
    let mut text = String::new();
    let mut structured = None;
    while let Some(item) = stream.next().await {
        match item? {
            AgentEvent::Message {
                text: said,
                structured_output,
                ..
            } => {
                if !said.is_empty() {
                    text = said;
                }
                structured = structured_output.or(structured);
            }
            AgentEvent::TurnCompleted {
                final_text,
                structured_output,
                ..
            } => {
                if !final_text.is_empty() {
                    text = final_text;
                }
                structured = structured_output.or(structured);
                break;
            }
            AgentEvent::TurnFailed {
                message,
                error_class,
                reset_at,
                ..
            } => {
                let now = blocks.shared.clock.now_ms();
                let limits = &blocks.shared.usage_limits;
                match error_class {
                    agents::ErrorClass::RateLimit => {
                        limits.record(&provider_id, reset_at.as_deref(), now);
                    }
                    agents::ErrorClass::Auth | agents::ErrorClass::Environment if blocks.switch => {
                        limits.mark_unavailable(&provider_id, now);
                    }
                    _ => {}
                }
                return Err(EngineError::InvalidState(message));
            }
            _ => {}
        }
    }
    Ok((structured, text))
}

#[allow(clippy::too_many_arguments)]
fn build_prompt(
    repos: &[Repository],
    max_criteria: usize,
    conversation: Option<&str>,
    current: Option<&Backlog>,
    written: Option<&Understanding>,
    message: Option<&str>,
    routes: &Routes<'_>,
    ask: Ask,
) -> Result<String, EngineError> {
    let mut text = String::from("Repositories of the project:");
    for repo in repos {
        text.push_str(&format!(
            "\n- {} ({}): {}",
            repo.name, repo.stack, repo.path
        ));
    }
    text.push_str(&format!(
        "\n\nAt most {max_criteria} acceptance criteria per task."
    ));
    if ask.chooses_workflow() {
        routes.write(&mut text);
    }
    if let Some(conversation) = conversation {
        text.push_str(&format!("\n\nConversation of the session:\n{conversation}"));
    }
    text.push_str(ask_instructions(ask));
    if ask.wants_tasks() {
        text.push_str(TASKS_DUTY);
    }
    let understanding = written.or_else(|| {
        current
            .and_then(|backlog| backlog.understanding.as_ref())
            .filter(|_| !ask.wants_understanding())
    });
    if let Some(understanding) = understanding {
        text.push_str(&format!(
            "\n\nUnderstanding of the request:\n{}",
            serde_json::to_string(understanding)?
        ));
    }
    // A plan made before levels moves to the tasks with the workflow the user
    // confirmed, so the tasks are written knowing what was chosen.
    if ask == Ask::Tasks
        && let Some(chosen) = current.filter(|backlog| backlog.level.is_none())
    {
        text.push_str(&format!(
            "\n\nWorkflow the user chose: route {}; exceptions to the project workflow: {}",
            serde_json::to_string(&chosen.route.unwrap_or(protocol::WorkflowRoute::Full))?,
            serde_json::to_string(&chosen.advice)?
        ));
    }
    if let Some(current) = current {
        let created: Vec<&str> = current
            .items
            .iter()
            .filter(|item| item.feature_id.is_some())
            .map(|item| item.key.as_str())
            .collect();
        text.push_str(&format!(
            "\n\nCurrent backlog:\n{}\nStages: {}\nAlready created: {}",
            serde_json::to_string(&current.items)?,
            serde_json::to_string(&current.stages)?,
            created.join(", ")
        ));
    }
    if let Some(message) = message {
        text.push_str(&format!("\n\nThe user asks for this change:\n{message}"));
    }
    Ok(text)
}

/// Where a plan stands, from what is saved: nothing yet is the start, a confirmed
/// one is changed as tasks, and an open one continues in its own step.
fn phase_of(current: Option<&Backlog>) -> BacklogPhase {
    match current {
        None => BacklogPhase::Understanding,
        Some(backlog) if backlog.approved_at.is_some() => BacklogPhase::Tasks,
        Some(backlog) => backlog.phase,
    }
}

/// Devs of a large request whose Coordinator did not say how many.
const DEFAULT_LARGE_DEV_SEATS: usize = 2;

const TASKS_DUTY: &str = "Each task has a `developerPlan`: the steps the developer agent will do, in order, concrete about files and checks, and an `assignee`: who of the team builds it. Choose the `delivery`. What the user asked for, in the conversation or in a rule of yours or of the project, decides it: \"one pull request per task\" is `per_task` (a task's subtasks never get a pull request of their own), \"one branch\" or \"one pull request per repository\" is `combined`. Follow it even if you would split the work differently. Only when nobody asked, choose by how many pull requests make a coherent review, never more than a person would open by hand for this work. `combined` joins the tasks and opens one pull request per repository at the end: use it when the tasks build one feature, depend on each other in a chain, or are too small to be worth reviewing alone (a type, a store, a screen of the same flow). `per_task` gives each task its own pull request, reviewed by another dev and done when the user merges it: use it only when the tasks are independent, each can ship on its own and each is big enough for a reviewer to want it apart. When in doubt, `combined`. Say in `deliveryReason` what decided it: the user's request or your own judgment.";

fn ask_instructions(ask: Ask) -> &'static str {
    match ask {
        Ask::Understanding => {
            "\n\nPhase: understanding. Say what you understood of the request in `understanding`; state what you took for granted in `assumptions`, never ask questions. Return no tasks. Only when the whole request is small (one to four tasks) and clear, return those tasks, each with its developerPlan, plus `workflow`, and skip the other phases."
        }
        Ask::Workflow => {
            "\n\nPhase: workflow. The understanding is confirmed. Return no tasks: only `workflow`: the route, the steps that should differ from the project and the rules the request implies for a step. The user confirms this workflow first; the tasks are written under it afterwards."
        }
        Ask::Coordinator => {
            "\n\nPhase: understanding, as the Coordinator of a large request. Say what you understood in `understanding`: the goal, what will be done, what will not, and what you took for granted; never ask questions. In `teamReason`, tell the user in two or three plain sentences why this request needs the team: the parts it touches and what can be built at the same time. In `devSeats`, say how many devs can work at the same time (1 to 4): one for each part that can be built apart. Return no tasks: the Tech Lead writes them next from your understanding, and the user approves both together."
        }
        Ask::Plan => {
            "\n\nPhase: plan, as the Tech Lead of a medium request, alone. In one answer say what you understood in `understanding` (short; never ask questions), propose the tasks and say in `teamReason`, in one plain sentence, who builds them and why that is enough. "
        }
        Ask::Tasks => "\n\nPhase: tasks. Propose the tasks that build the understanding below. ",
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Proposal {
    #[serde(default)]
    understanding: Option<Understanding>,
    summary: String,
    stages: Vec<BacklogStage>,
    tasks: Vec<BacklogItem>,
    #[serde(default)]
    workflow: Option<RawWorkflow>,
    #[serde(default)]
    delivery: Option<protocol::DeliveryMode>,
    #[serde(default)]
    delivery_reason: Option<String>,
    #[serde(default)]
    team_reason: Option<String>,
    /// How many devs a large request needs at once, as the Coordinator sees it.
    #[serde(default)]
    dev_seats: Option<usize>,
}

/// The workflows a request can run, as the agent is told about them.
struct Routes<'a> {
    full: &'a [WorkflowStep],
    /// `None` when the project wrote its own workflow: the short route is not offered.
    short: Option<&'a [WorkflowStep]>,
    usable: &'a UsableProviders,
}

impl Routes<'_> {
    fn write(&self, text: &mut String) {
        let list = |steps: &[WorkflowStep]| {
            steps
                .iter()
                .map(|step| {
                    let mut line = if step.provider.is_empty() {
                        format!("\n- {}: {} (no agent; only rules)", step.id, step.agent)
                    } else {
                        format!(
                            "\n- {}: {} ({}, {})",
                            step.id,
                            step.agent,
                            step.provider,
                            step.model.as_deref().unwrap_or("default model")
                        )
                    };
                    for rule in &step.rules {
                        line.push_str(&format!("\n    rule: {rule}"));
                    }
                    line
                })
                .collect::<String>()
        };
        if !self.full.is_empty() {
            text.push_str("\n\nRoute \"full\", the workflow of the project:");
            text.push_str(&list(self.full));
        }
        if let Some(short) = self.short.filter(|short| !short.is_empty()) {
            text.push_str("\n\nRoute \"short\", with no architecture step:");
            text.push_str(&list(short));
        }
        text.push_str("\n\nAgents that can run now (provider: models):");
        for id in self.usable.ids() {
            text.push_str(&format!(
                "\n- {id}: {}",
                match self.usable.models_of(id) {
                    [] => "default model".to_owned(),
                    models => models.join(", "),
                }
            ));
        }
    }
}

impl Proposal {
    fn lacks_plan(&self) -> bool {
        self.tasks.iter().any(|task| task.developer_plan.is_empty())
    }

    fn fits(&self, max_criteria: usize) -> bool {
        self.tasks
            .iter()
            .all(|task| task.criteria.len() <= max_criteria)
    }
}

fn proposal_schema(ask: Ask) -> Value {
    let text = json!({ "type": "string", "minLength": 1 });
    let object = |required: &[&str], properties: Value| {
        json!({ "type": "object", "additionalProperties": false,
                "required": required, "properties": properties })
    };
    let zone = object(
        &["repo", "paths"],
        json!({ "repo": text, "paths": { "type": "array", "items": text } }),
    );
    let task = object(
        &[
            "key",
            "title",
            "summary",
            "criteria",
            "zones",
            "dependsOn",
            "size",
            "stage",
        ],
        json!({
            "key": text, "title": text, "summary": text,
            "criteria": { "type": "array", "minItems": 1, "items": text },
            "zones": { "type": "array", "minItems": 1, "items": zone },
            "dependsOn": { "type": "array", "items": text },
            "size": { "type": "string", "enum": ["small", "normal", "delicate"] },
            "stage": { "type": "string" },
            "developerPlan": { "type": "array", "items": text },
            "assignee": { "type": "string" },
        }),
    );
    let workflow = object(
        &["route", "reason", "steps"],
        json!({
            "route": { "type": "string", "enum": ["short", "full"] },
            "reason": text,
            "steps": { "type": "array", "items": object(
                &["step", "provider", "model", "reason", "rules"],
                json!({ "step": text, "provider": { "type": "string" },
                        "model": { "type": "string" }, "reason": text,
                        "rules": { "type": "array", "items": text } }),
            ) },
        }),
    );
    let understanding = object(
        &["goal", "scope", "outOfScope", "assumptions"],
        json!({
            "goal": text,
            "scope": { "type": "array", "items": text },
            "outOfScope": { "type": "array", "items": text },
            "assumptions": { "type": "array", "items": text },
        }),
    );
    let mut required = vec!["summary", "stages", "tasks"];
    if ask.wants_understanding() {
        required.push("understanding");
    }
    object(
        &required,
        json!({
            "understanding": understanding,
            "workflow": workflow,
            "summary": { "type": "string" },
            "stages": { "type": "array",
                        "items": object(&["name", "summary"], json!({ "name": text, "summary": text })) },
            "tasks": { "type": "array", "items": task },
            "delivery": { "type": "string", "enum": ["per_task", "combined"] },
            "deliveryReason": { "type": "string" },
            "teamReason": { "type": "string" },
            "devSeats": { "type": "integer", "minimum": 1, "maximum": 4 },
        }),
    )
}

fn parse(
    (structured, text): &(Option<Value>, String),
    repo_names: &[String],
    ask: Ask,
) -> Result<Proposal, Vec<String>> {
    // A workflow proposal is welcome but a proposal without it is still one: the
    // project workflow runs. So is one that does not tell what it understood: it
    // can be a small feature that skips the steps, or the tasks of a medium one.
    let mut schema = proposal_schema(ask);
    if ask != Ask::Coordinator
        && let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut)
    {
        required.retain(|name| name != "understanding");
    }
    let value = match structured {
        Some(value) => {
            agents::validate_json_schema(&schema, value)?;
            value.clone()
        }
        None => agents::extract_and_validate(text, &schema)?,
    };
    let mut proposal: Proposal =
        serde_json::from_value(value).map_err(|err| vec![err.to_string()])?;
    for task in &mut proposal.tasks {
        task.stage = task.stage.take().filter(|stage| !stage.trim().is_empty());
        task.feature_id = None;
    }
    let needs_tasks = match ask {
        Ask::Workflow | Ask::Coordinator => false,
        Ask::Understanding => proposal.understanding.is_none(),
        Ask::Tasks | Ask::Plan => true,
    };
    if proposal.tasks.is_empty() && needs_tasks {
        return Err(vec![match ask {
            Ask::Understanding => {
                "say what you understood in `understanding`, or return the tasks".to_owned()
            }
            _ => "return at least one task".to_owned(),
        }]);
    }
    if ask == Ask::Coordinator {
        // The Tech Lead writes the tasks.
        proposal.tasks.clear();
        proposal.stages.clear();
    }
    let unknown: BTreeSet<&str> = proposal
        .tasks
        .iter()
        .flat_map(|task| &task.zones)
        .map(|zone| zone.repo.as_str())
        .filter(|repo| !repo_names.iter().any(|name| name == repo))
        .collect();
    if !unknown.is_empty() {
        return Err(vec![format!(
            "unknown repositories: {}",
            unknown.into_iter().collect::<Vec<_>>().join(", ")
        )]);
    }
    Ok(proposal)
}

fn check_graph(items: &[BacklogItem]) -> Result<(), String> {
    let entries: Vec<_> = items
        .iter()
        .map(|item| thread_backlog::entry(item, WorkState::Pending))
        .collect();
    validate_backlog(&entries)
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Cuts a task with too many criteria into a chain of parts. What depended on it
/// waits for the last one.
fn split_large(tasks: &mut Vec<BacklogItem>, max_criteria: usize) {
    let mut last_part = HashMap::new();
    let mut split = Vec::new();
    for task in tasks.drain(..) {
        if task.criteria.len() <= max_criteria {
            split.push(task);
            continue;
        }
        let parts: Vec<Vec<String>> = task
            .criteria
            .chunks(max_criteria)
            .map(<[String]>::to_vec)
            .collect();
        let total = parts.len();
        let mut previous: Option<String> = None;
        for (index, criteria) in parts.into_iter().enumerate() {
            let mut part = task.clone();
            part.criteria = criteria;
            part.title = format!("{} ({}/{total})", task.title, index + 1);
            if let Some(previous) = previous {
                part.key = format!("{}-{}", task.key, index + 1);
                part.depends_on = vec![previous];
            }
            previous = Some(part.key.clone());
            split.push(part);
        }
        if let Some(last) = previous {
            last_part.insert(task.key, last);
        }
    }
    for task in &mut split {
        // The parts of one task already depend on each other.
        let own = task.key.clone();
        for dependency in &mut task.depends_on {
            if let Some(last) = last_part.get(dependency.as_str())
                && !own.starts_with(dependency.as_str())
            {
                dependency.clone_from(last);
            }
        }
    }
    *tasks = split;
}

/// A task that was already created stays as it is, whatever the new version says.
fn keep_created(current: Option<&Backlog>, proposed: Vec<BacklogItem>) -> Vec<BacklogItem> {
    let created: Vec<&BacklogItem> = current
        .into_iter()
        .flat_map(|backlog| &backlog.items)
        .filter(|item| item.feature_id.is_some())
        .collect();
    let mut items: Vec<BacklogItem> = created.iter().map(|item| (*item).clone()).collect();
    items.extend(
        proposed
            .into_iter()
            .filter(|task| !created.iter().any(|item| item.key == task.key)),
    );
    items
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn task(key: &str, criteria: usize, depends_on: &[&str]) -> Value {
        json!({ "key": key, "title": key, "summary": "s", "size": "normal", "stage": "",
                "criteria": (0..criteria).map(|n| format!("c{n}")).collect::<Vec<_>>(),
                "zones": [{ "repo": "app", "paths": [key] }], "dependsOn": depends_on })
    }

    fn answer(tasks: Vec<Value>) -> (Option<Value>, String) {
        (
            Some(json!({ "summary": "s", "stages": [], "tasks": tasks })),
            String::new(),
        )
    }

    #[test]
    fn a_task_over_the_limit_is_cut_into_a_chain() {
        let repos = ["app".to_owned()];
        let mut proposal = parse(
            &answer(vec![task("big", 5, &[]), task("after", 1, &["big"])]),
            &repos,
            Ask::Tasks,
        )
        .unwrap();
        split_large(&mut proposal.tasks, 2);
        let shape: Vec<_> = proposal
            .tasks
            .iter()
            .map(|t| (t.key.as_str(), t.criteria.len(), t.depends_on.join(",")))
            .collect();
        assert_eq!(
            shape,
            [
                ("big", 2, String::new()),
                ("big-2", 2, "big".to_owned()),
                ("big-3", 1, "big-2".to_owned()),
                ("after", 1, "big-3".to_owned()),
            ]
        );
        assert!(check_graph(&proposal.tasks).is_ok());
    }

    #[test]
    fn a_task_without_a_zone_or_with_another_repo_is_refused() {
        let repos = ["app".to_owned()];
        let mut nowhere = task("a", 1, &[]);
        nowhere["zones"] = json!([]);
        assert!(parse(&answer(vec![nowhere]), &repos, Ask::Tasks).is_err());
        assert!(
            parse(
                &answer(vec![task("a", 1, &[])]),
                &["otro".to_owned()],
                Ask::Tasks
            )
            .is_err()
        );
        assert!(parse(&answer(vec![]), &repos, Ask::Tasks).is_err());
    }
}
