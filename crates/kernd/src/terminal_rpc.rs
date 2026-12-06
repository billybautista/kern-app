//! JSON-RPC handlers for `terminal.*`.

use std::path::PathBuf;

use protocol::{
    RpcError, TerminalCloseParams, TerminalListParams, TerminalListResult, TerminalOkResult,
    TerminalOpenParams, TerminalOpenResult, TerminalReadParams, TerminalReadResult,
    TerminalResizeParams, TerminalWriteParams,
};
use serde_json::Value;
use store::WorktreeState;

use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};
use crate::terminal::{OpenPtyRequest, TerminalError};

pub async fn handle_open(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalOpenParams = parse_params(params)?;
    let cwd = resolve_cwd(ctx, &params).await?;
    let repo = ctx
        .store
        .get_repository(&params.workspace_id, &params.repo_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let session = ctx
        .terminals
        .open_pty(OpenPtyRequest {
            workspace_id: params.workspace_id,
            repo_id: params.repo_id,
            feature_id: params.feature_id,
            label: repo.name,
            cwd,
            cols: params.cols,
            rows: params.rows,
        })
        .await
        .map_err(|err| map_terminal_error(err, &ctx.secrets))?;
    to_value(&TerminalOpenResult { session })
}

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalListParams = parse_params(params)?;
    ctx.store
        .get_workspace(&params.workspace_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let sessions = ctx.terminals.list(
        &params.workspace_id,
        params.repo_id.as_deref(),
        params.feature_id.as_deref(),
    );
    to_value(&TerminalListResult { sessions })
}

pub async fn handle_read(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalReadParams = parse_params(params)?;
    let read = ctx
        .terminals
        .read(&params.session_id, params.after_seq)
        .map_err(|err| map_terminal_error(err, &ctx.secrets))?;
    to_value(&TerminalReadResult {
        session: read.session,
        chunks: read.chunks,
        next_seq: read.next_seq,
        truncated: read.truncated,
        has_more: read.has_more,
    })
}

pub async fn handle_write(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalWriteParams = parse_params(params)?;
    ctx.terminals
        .write(&params.session_id, &params.text)
        .await
        .map_err(|err| map_terminal_error(err, &ctx.secrets))?;
    to_value(&TerminalOkResult { ok: true })
}

pub async fn handle_resize(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalResizeParams = parse_params(params)?;
    ctx.terminals
        .resize(&params.session_id, params.cols, params.rows)
        .await
        .map_err(|err| map_terminal_error(err, &ctx.secrets))?;
    to_value(&TerminalOkResult { ok: true })
}

pub async fn handle_close(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TerminalCloseParams = parse_params(params)?;
    ctx.terminals
        .close(&params.session_id)
        .await
        .map_err(|err| map_terminal_error(err, &ctx.secrets))?;
    to_value(&TerminalOkResult { ok: true })
}

async fn resolve_cwd(ctx: &RpcContext, params: &TerminalOpenParams) -> Result<PathBuf, RpcError> {
    let path = if let Some(feature_id) = &params.feature_id {
        let feature = ctx
            .store
            .get_feature(feature_id)
            .await
            .map_err(|err| map_store_error(err, &ctx.secrets))?;
        if feature.workspace_id != params.workspace_id {
            return Err(RpcError::not_found(
                "feature does not belong to the workspace",
            ));
        }
        let worktree = ctx
            .store
            .get_feature_worktree(feature_id, &params.repo_id)
            .await
            .map_err(|err| map_store_error(err, &ctx.secrets))?
            .ok_or_else(|| RpcError::not_found("feature worktree is not registered"))?;
        if worktree.state != WorktreeState::Active {
            return Err(RpcError::invalid_state("feature worktree is not available"));
        }
        PathBuf::from(worktree.path)
    } else {
        let repo = ctx
            .store
            .get_repository(&params.workspace_id, &params.repo_id)
            .await
            .map_err(|err| map_store_error(err, &ctx.secrets))?;
        PathBuf::from(repo.path)
    };

    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path)
            .map_err(|_| RpcError::invalid_state("terminal directory does not exist"))?;
        if !meta.is_dir() {
            return Err(RpcError::invalid_state(
                "terminal directory is not a directory",
            ));
        }
        Ok(path)
    })
    .await
    .map_err(|err| RpcError::internal_error(err.to_string()))?
}

pub fn map_terminal_error(
    err: TerminalError,
    secrets: &crate::secrets::SecretRegistry,
) -> RpcError {
    match err {
        TerminalError::NotFound => RpcError::not_found("terminal session not found"),
        TerminalError::ReadOnly => RpcError::invalid_state("verification sessions are read-only"),
        TerminalError::NotRunning => RpcError::invalid_state("terminal session is not running"),
        TerminalError::Invalid(message) => RpcError::invalid_params(secrets.redact(&message)),
        TerminalError::Io(message) => RpcError::internal_error(secrets.redact(&message)),
    }
}
