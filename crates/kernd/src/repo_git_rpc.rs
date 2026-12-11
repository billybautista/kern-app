//! JSON-RPC handlers for `repo.clone`, `repo.branches`, `repo.switch_branch`,
//! `thread.local_work`, `thread.environment` and `repo.publish_local_work`.

use std::path::PathBuf;
use std::time::Duration;

use git::GitCli;
use protocol::{
    RepoAddParams, RepoBranchesParams, RepoBranchesResult, RepoCloneParams,
    RepoPublishLocalWorkParams, RepoPublishLocalWorkResult, RepoSwitchBranchParams, RpcError,
    ThreadEnvironmentParams, ThreadEnvironmentResult, ThreadLocalWorkParams, ThreadLocalWorkResult,
};
use serde_json::Value;

use crate::feature_rpc::map_engine_error;
use crate::rpc::{RpcContext, map_store_error, parse_params, repo_add, to_value};

const PUBLISH_MESSAGE: &str = "Commit local work so Kern's tasks start from it";

/// Cloning a large repository takes longer than any other git call.
const CLONE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

fn git_error(err: &git::GitError, ctx: &RpcContext) -> RpcError {
    match err {
        git::GitError::Parse(message) => RpcError::invalid_params(ctx.secrets.redact(message)),
        other => RpcError::internal_error(ctx.secrets.redact(&other.to_string())),
    }
}

pub async fn handle_clone(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: RepoCloneParams = parse_params(params)?;
    let url = git::clone_url(&params.url).map_err(|err| git_error(&err, ctx))?;
    let name = match params.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => git::clone_folder_name(&url),
    };
    let mut config = ctx.git_config.clone();
    config.git_timeout = CLONE_TIMEOUT;
    let target = git::clone_repository(
        &GitCli::new(config),
        &url,
        &PathBuf::from(&params.parent_dir),
        &name,
    )
    .await
    .map_err(|err| git_error(&err, ctx))?;
    let added = repo_add(
        RepoAddParams {
            workspace_id: params.workspace_id,
            project_id: params.project_id,
            path: target.to_string_lossy().into_owned(),
            name: Some(name),
            stack: None,
            package_manager: None,
            commands: None,
            port: None,
            env_files: None,
        },
        ctx,
    )
    .await?;
    to_value(&added)
}

async fn branches_of(repo_id: &str, ctx: &RpcContext) -> Result<(GitCli, PathBuf), RpcError> {
    let repo = ctx
        .store
        .get_repository_by_id(repo_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    Ok((
        GitCli::new(ctx.git_config.clone()),
        PathBuf::from(repo.path),
    ))
}

async fn branch_list(
    cli: &GitCli,
    path: &std::path::Path,
    ctx: &RpcContext,
) -> Result<RepoBranchesResult, RpcError> {
    let list = git::list_branches(cli, path)
        .await
        .map_err(|err| git_error(&err, ctx))?;
    Ok(RepoBranchesResult {
        current: list.current,
        branches: list.branches,
        dirty: list.dirty,
    })
}

pub async fn handle_branches(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: RepoBranchesParams = parse_params(params)?;
    let (cli, path) = branches_of(&params.repo_id, ctx).await?;
    to_value(&branch_list(&cli, &path, ctx).await?)
}

pub async fn handle_switch_branch(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: RepoSwitchBranchParams = parse_params(params)?;
    let (cli, path) = branches_of(&params.repo_id, ctx).await?;
    git::switch_branch(&cli, &path, &params.branch, params.create)
        .await
        .map_err(|err| git_error(&err, ctx))?;
    to_value(&branch_list(&cli, &path, ctx).await?)
}

pub async fn handle_thread_local_work(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadLocalWorkParams = parse_params(params)?;
    let repos = ctx
        .engine
        .thread_local_work(&params.thread_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&ThreadLocalWorkResult { repos })
}

pub async fn handle_thread_environment(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ThreadEnvironmentParams = parse_params(params)?;
    let issues = ctx
        .engine
        .thread_environment(&params.thread_id, params.refresh)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&ThreadEnvironmentResult { issues })
}

/// The user asked for it from the plan: it is the one time Kern commits on the
/// user's own branch. Secret files stay out; a file with a secret value in it
/// stops everything.
pub async fn handle_publish_local_work(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: RepoPublishLocalWorkParams = parse_params(params)?;
    let repo = ctx
        .store
        .get_repository_by_id(&params.repo_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let cli = GitCli::new(ctx.git_config.clone());
    let path = PathBuf::from(&repo.path);
    let work = git::local_work(&cli, &path)
        .await
        .map_err(|err| git_error(&err, ctx))?;
    if !work.on_base_branch() {
        return Err(RpcError::invalid_state(format!(
            "{} está en la branch {}, y las tasks parten de {}: mergeala o cambiá a {}",
            repo.name,
            work.branch.as_deref().unwrap_or("(sin branch)"),
            work.base_branch,
            work.base_branch
        )));
    }
    let state = git::read_checkout_state(&cli, &path)
        .await
        .map_err(|err| git_error(&err, ctx))?;
    if !state.conflicted.is_empty() {
        return Err(RpcError::invalid_state(format!(
            "{} tiene conflictos sin resolver: {}",
            repo.name,
            state.conflicted.join(", ")
        )));
    }
    let mut paths: Vec<String> = state
        .staged
        .iter()
        .chain(&state.unstaged)
        .map(|entry| entry.path.clone())
        .chain(state.untracked.iter().cloned())
        .collect();
    paths.sort();
    paths.dedup();
    let (skipped, paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|path| {
        git::is_sensitive_file_path(path) || repo.env_files.iter().any(|name| name == path)
    });
    for file in &paths {
        if crate::chat_delivery::has_secret(&ctx.secrets, &path.join(file)).await {
            return Err(RpcError::invalid_state(format!(
                "{file} tiene un valor secreto; no subí nada"
            )));
        }
    }
    let commit =
        git::commit_and_push_to_base(&cli, &path, &work.base_branch, &paths, PUBLISH_MESSAGE)
            .await
            .map_err(|err| {
                RpcError::invalid_state(ctx.secrets.redact(&format!(
                "no pude subir {}: {err}. Si origin tiene commits nuevos, traelos y probá de nuevo",
                repo.name
            )))
            })?;
    to_value(&RepoPublishLocalWorkResult {
        branch: work.base_branch,
        commit,
        skipped,
    })
}
