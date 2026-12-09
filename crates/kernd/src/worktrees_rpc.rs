//! `worktrees.list` and `worktrees.cleanup`.

use protocol::{RpcError, WorktreesParams};
use serde_json::Value;

use crate::feature_rpc::map_engine_error;
use crate::rpc::{RpcContext, parse_params, to_value};

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: WorktreesParams = parse_params(params)?;
    let result = ctx
        .engine
        .worktrees(&params.workspace_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_cleanup(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: WorktreesParams = parse_params(params)?;
    let result = ctx
        .engine
        .cleanup_worktrees(&params.workspace_id)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}
