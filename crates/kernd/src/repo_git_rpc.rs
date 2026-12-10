//! JSON-RPC handlers for `repo.clone`, `repo.branches` and `repo.switch_branch`.

use std::path::PathBuf;
use std::time::Duration;

use git::GitCli;
use protocol::{
    RepoAddParams, RepoBranchesParams, RepoBranchesResult, RepoCloneParams, RepoSwitchBranchParams,
    RpcError,
};
use serde_json::Value;

use crate::rpc::{RpcContext, map_store_error, parse_params, repo_add, to_value};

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
