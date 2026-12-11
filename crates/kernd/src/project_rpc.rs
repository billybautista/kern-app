//! JSON-RPC handlers for `project.*` and `thread.*` methods.

use engine::EngineError;
use protocol::{
    ChatArchiveParams, ChatCreateParams, ChatPermission, FeatureCreateParams, PlanWaiting,
    ProjectCreateParams, ProjectDeleteResult, ProjectIdParams, ProjectInfo, ProjectListParams,
    ProjectListResult, ProjectUpdateParams, RpcError, ThreadBacklogApproveParams,
    ThreadBacklogMessageParams, ThreadBacklogMessageResult, ThreadBacklogSaveParams,
    ThreadCreateParams, ThreadCreateTaskParams, ThreadCreateTaskResult, ThreadDeleteParams,
    ThreadDeleteResult, ThreadDeliveryApproveParams, ThreadDeliveryRejectParams, ThreadIdParams,
    ThreadInfo, ThreadListParams, ThreadListResult, ThreadMoveParams,
};
use serde_json::Value;
use store::{Project, ProjectUpdate, StoreError, TaskTarget, Thread};

use crate::feature_rpc::map_engine_error;
use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

fn project_info(project: Project, ctx: &RpcContext) -> ProjectInfo {
    ProjectInfo {
        id: project.id,
        workspace_id: project.workspace_id,
        name: ctx.secrets.redact(&project.name),
        goal: project.goal.map(|goal| ctx.secrets.redact(&goal)),
        is_general: project.is_general,
        repo_ids: project.repo_ids,
        workflow_yaml: project.workflow_yaml.map(|yaml| ctx.secrets.redact(&yaml)),
        created_at: project.created_at,
        updated_at: project.updated_at,
    }
}

/// A plan that is not confirmed yet waits for the user, with or without questions.
async fn plan_waiting(thread_id: &str, ctx: &RpcContext) -> Result<Option<PlanWaiting>, RpcError> {
    let latest = ctx
        .store
        .latest_thread_backlog(thread_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    Ok(latest.and_then(|record| {
        if record.approved_at.is_some() {
            return None;
        }
        let has_questions = serde_json::from_str::<Value>(&record.notes_json)
            .ok()
            .and_then(|notes| {
                notes
                    .get("questions")
                    .and_then(Value::as_array)
                    .map(|list| !list.is_empty())
            })
            .unwrap_or(false);
        Some(if has_questions {
            PlanWaiting::Questions
        } else {
            PlanWaiting::Approval
        })
    }))
}

async fn thread_info(thread: Thread, ctx: &RpcContext) -> Result<ThreadInfo, RpcError> {
    let mut features = Vec::with_capacity(thread.feature_ids.len());
    for id in &thread.feature_ids {
        let summary = ctx.engine.feature_summary(id).await;
        features.push(summary.map_err(|err| map_engine_error(err, &ctx.secrets))?);
    }
    let chat_status = match &thread.chat_id {
        Some(chat_id) => ctx
            .store
            .get_chat(chat_id)
            .await
            .ok()
            .map(|chat| crate::chat::status_from_store(chat.status)),
        None => None,
    };
    let chat_waiting = thread
        .chat_id
        .as_deref()
        .and_then(|chat_id| ctx.chats.waiting(chat_id));
    let plan_waiting = plan_waiting(&thread.id, ctx).await?;
    let providers = match &thread.chat_id {
        Some(chat_id) => ctx
            .store
            .list_chat_providers(chat_id)
            .await
            .map_err(|err| store_error(err, ctx))?,
        None => Vec::new(),
    };
    Ok(ThreadInfo {
        id: thread.id,
        project_id: thread.project_id,
        workspace_id: thread.workspace_id,
        title: ctx.secrets.redact(&thread.title),
        chat_id: thread.chat_id,
        chat_status,
        chat_waiting,
        plan_waiting,
        providers,
        features,
        archived: thread.archived,
        created_at: thread.created_at,
        updated_at: thread.updated_at,
    })
}

fn store_error(err: StoreError, ctx: &RpcContext) -> RpcError {
    map_store_error(err, &ctx.secrets)
}

pub async fn handle_create(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectCreateParams = parse_params(params)?;
    let project = ctx
        .store
        .create_project(
            &params.workspace_id,
            &ctx.secrets.redact(&params.name),
            params.goal.map(|goal| ctx.secrets.redact(&goal)).as_deref(),
            params.repo_ids.as_deref(),
        )
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&project_info(project, ctx))
}

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectListParams = parse_params(params)?;
    let projects = ctx
        .store
        .list_projects(&params.workspace_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .map(|project| project_info(project, ctx))
        .collect();
    to_value(&ProjectListResult { projects })
}

pub async fn handle_update(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectUpdateParams = parse_params(params)?;
    let workflow_yaml = params.workflow_yaml.map(|yaml| ctx.secrets.redact(&yaml));
    let repo_ids = params.repo_ids.as_deref();
    check_workflow(&params.project_id, workflow_yaml.as_deref(), repo_ids, ctx).await?;
    let update = ProjectUpdate {
        name: params.name.map(|name| ctx.secrets.redact(&name)),
        goal: params.goal.map(|goal| ctx.secrets.redact(&goal)),
        repo_ids: params.repo_ids,
        workflow_yaml,
    };
    let project = ctx
        .store
        .update_project(&params.project_id, update)
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&project_info(project, ctx))
}

/// Rejects a new workflow that breaks a guarantee, or that names a repository the
/// project will not have after this change. Nothing is written when it fails.
async fn check_workflow(
    project_id: &str,
    yaml: Option<&str>,
    new_repo_ids: Option<&[String]>,
    ctx: &RpcContext,
) -> Result<(), RpcError> {
    // Empty goes back to the default template.
    let Some(yaml) = yaml.filter(|yaml| !yaml.trim().is_empty()) else {
        return Ok(());
    };
    let project = ctx
        .store
        .get_project(project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    let repo_ids = new_repo_ids.unwrap_or(&project.repo_ids);
    let known_repos = ctx
        .store
        .list_repositories(&project.workspace_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .filter(|repo| repo_ids.contains(&repo.id))
        .map(|repo| repo.name)
        .collect();
    let context = engine::WorkflowValidationContext {
        known_repos: Some(known_repos),
        known_providers: None,
        resolved_repos: None,
    };
    engine::parse_and_validate_workflow(yaml, Some(&context))
        .map(drop)
        .map_err(|errors| {
            map_engine_error(engine::EngineError::WorkflowInvalid(errors), &ctx.secrets)
        })
}

pub async fn handle_delete(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ProjectIdParams = parse_params(params)?;
    let moved = ctx
        .store
        .delete_project(&params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&ProjectDeleteResult {
        moved_threads: u32::try_from(moved).unwrap_or(u32::MAX),
    })
}

/// The worktree of a chat that writes in its own worktree. Like the ones of the
/// tasks, it goes with the session; a failure only leaves the folder behind.
async fn discard_chat_worktree(chat_id: &str, ctx: &RpcContext) {
    let Ok(chat) = ctx.store.get_chat(chat_id).await else {
        return;
    };
    let (Some(branch), Some(repo_id)) = (chat.worktree_branch, chat.repo_id) else {
        return;
    };
    let Ok(repo) = ctx.store.get_repository_by_id(&repo_id).await else {
        return;
    };
    let info = git::WorktreeInfo {
        repo_path: std::path::PathBuf::from(repo.path),
        path: std::path::PathBuf::from(chat.working_dir),
        branch,
        base_branch: String::new(),
        base_sha: String::new(),
        manifest_fingerprint: String::new(),
        installed: true,
    };
    let cli = git::GitCli::new(ctx.git_config.clone());
    if let Err(err) = git::discard_worktrees(&cli, &[info]).await {
        tracing::warn!(chat_id = %chat_id, error = %err, "chat worktree not removed");
    }
}

pub async fn handle_thread_delete(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadDeleteParams = parse_params(params)?;
    let thread = ctx
        .store
        .get_thread(&params.thread_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    let force = params.force.unwrap_or(false);
    // Stops the chat's own work first; if it cannot, the store still decides.
    if let Some(chat_id) = &thread.chat_id {
        let _ = ctx
            .chats
            .archive(ChatArchiveParams {
                chat_id: chat_id.clone(),
            })
            .await;
    }
    if force {
        // The user was told the work is lost: nothing of the session keeps running.
        ctx.engine
            .discard_thread_work(&params.thread_id)
            .await
            .map_err(|err| map_engine_error(err, &ctx.secrets))?;
        if let Some(chat_id) = &thread.chat_id {
            discard_chat_worktree(chat_id, ctx).await;
        }
    }
    if ctx
        .store
        .thread_has_running_task(&params.thread_id)
        .await
        .map_err(|err| store_error(err, ctx))?
    {
        return Err(RpcError::invalid_state(
            "la sesión tiene tasks en curso: cancelalas o esperá a que terminen",
        ));
    }
    // Before the rows go: they say where each worktree is. A failure only leaves
    // the folder behind, it must not keep the user from deleting the session.
    for feature_id in &thread.feature_ids {
        if let Err(err) = ctx.engine.release_task_worktrees(feature_id).await {
            tracing::warn!(feature_id = %feature_id, error = %err, "worktree not released");
        }
    }
    let deleted = ctx
        .store
        .delete_thread(&params.thread_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&ThreadDeleteResult {
        deleted_tasks: u32::try_from(deleted).unwrap_or(u32::MAX),
    })
}

pub async fn handle_thread_create(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadCreateParams = parse_params(params)?;
    let project = ctx
        .store
        .get_project(&params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    // Before the chat creates its worktree.
    if let Some(repo_id) = &params.repo_id
        && !project.repo_ids.contains(repo_id)
    {
        return Err(RpcError::invalid_params(
            "el repositorio no es de este proyecto",
        ));
    }
    // Being in a project is the permission: the session writes in every
    // repository of the project and starts in the first one.
    let repo_id = params.repo_id.or_else(|| project.repo_ids.first().cloned());
    let permission = if repo_id.is_some() && params.permission != ChatPermission::WriteWorktree {
        ChatPermission::WriteCheckout
    } else {
        params.permission
    };
    let chat = ctx
        .chats
        .create_in_project(
            ChatCreateParams {
                workspace_id: Some(project.workspace_id),
                repo_id,
                provider: params.provider,
                model: params.model,
                effort: params.effort,
                permission,
                title: params.title,
            },
            Some(&project.id),
        )
        .await?;
    let thread = ctx
        .store
        .thread_of_chat(&chat.id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&thread_info(thread, ctx).await?)
}

pub async fn handle_thread_list(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadListParams = parse_params(params)?;
    ctx.store
        .get_project(&params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    let records = ctx
        .store
        .list_threads(&params.project_id, params.include_archived.unwrap_or(false))
        .await
        .map_err(|err| store_error(err, ctx))?;
    let mut threads = Vec::with_capacity(records.len());
    for thread in records {
        threads.push(thread_info(thread, ctx).await?);
    }
    to_value(&ThreadListResult { threads })
}

pub async fn handle_thread_board(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let board = ctx
        .engine
        .thread_board(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&board)
}

pub async fn handle_thread_backlog(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .thread_backlog(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_backlog_save(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadBacklogSaveParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .save_thread_backlog(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_classify(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanClassifyParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .classify_thread_plan(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_advise(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanAdviseParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .advise_thread_plan(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_rules(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanRulesParams = parse_params(params)?;
    let params = protocol::ThreadPlanRulesParams {
        rules: params
            .rules
            .into_iter()
            .map(|rule| ctx.secrets.redact(&rule))
            .collect(),
        ..params
    };
    let backlog = ctx
        .engine
        .set_thread_plan_rules(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_agent(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanAgentParams = parse_params(params)?;
    let params = protocol::ThreadPlanAgentParams {
        rules: params
            .rules
            .into_iter()
            .map(|rule| ctx.secrets.redact(&rule))
            .collect(),
        ..params
    };
    let backlog = ctx
        .engine
        .set_thread_plan_agent(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_assign(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanAssignParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .assign_thread_plan_task(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_delivery(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanDeliveryParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .set_thread_plan_delivery(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_plan_save_workflow(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::ThreadPlanSaveWorkflowParams = parse_params(params)?;
    let backlog = ctx
        .engine
        .save_thread_plan_workflow(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&backlog)
}

pub async fn handle_thread_waves(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let waves = ctx
        .engine
        .thread_waves(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&waves)
}

pub async fn handle_thread_backlog_message(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadBacklogMessageParams = parse_params(params)?;
    match &params.split_feature_id {
        Some(feature_id) => {
            ctx.engine
                .propose_split(&params.thread_id, feature_id, params.message)
                .await
        }
        None => {
            ctx.engine
                .propose_backlog(&params.thread_id, params.message)
                .await
        }
    }
    .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&ThreadBacklogMessageResult { started: true })
}

pub async fn handle_thread_backlog_versions(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .thread_backlog_versions(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_backlog_approve(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadBacklogApproveParams = parse_params(params)?;
    let result = ctx
        .engine
        .approve_thread_backlog(&params.thread_id, params.version)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_delivery_get(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .thread_delivery(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_delivery_verify(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .verify_thread_delivery(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_delivery_approve(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadDeliveryApproveParams = parse_params(params)?;
    let result = ctx
        .engine
        .approve_thread_delivery(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_delivery_reject(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadDeliveryRejectParams = parse_params(params)?;
    let result = ctx
        .engine
        .reject_thread_delivery(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_thread_move(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadMoveParams = parse_params(params)?;
    let thread = ctx
        .store
        .move_thread(&params.thread_id, &params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    to_value(&thread_info(thread, ctx).await?)
}

pub async fn handle_thread_create_task(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadCreateTaskParams = parse_params(params)?;
    let (target, workspace_id) = match (&params.thread_id, &params.project_id) {
        (Some(id), None) => {
            let thread = ctx.store.get_thread(id).await;
            (TaskTarget::Thread(id), thread.map(|t| t.workspace_id))
        }
        (None, Some(id)) => {
            let project = ctx.store.get_project(id).await;
            (TaskTarget::Project(id), project.map(|p| p.workspace_id))
        }
        _ => {
            return Err(RpcError::invalid_params(
                "hay que pasar `threadId` o `projectId`, no los dos",
            ));
        }
    };
    let create = FeatureCreateParams {
        workspace_id: workspace_id.map_err(|err| store_error(err, ctx))?,
        title: params.title,
        description: params.description,
        attachments: params.attachments,
    };
    let (thread, feature_id) = async {
        let feature = ctx.engine.create_feature_in(target, create).await?;
        let thread = ctx.store.thread_of_feature(&feature.id).await?;
        Ok::<_, EngineError>((thread, feature.id))
    }
    .await
    .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&ThreadCreateTaskResult {
        thread: thread_info(thread, ctx).await?,
        feature_id,
    })
}
