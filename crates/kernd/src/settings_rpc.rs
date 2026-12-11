//! JSON-RPC handlers for app settings (`settings.*`).

use protocol::RpcError;
use serde_json::Value;

use crate::feature_rpc::map_engine_error;
use crate::rpc::{RpcContext, parse_params, to_value};

pub async fn handle_queue_limits_get(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    parse_params::<protocol::EmptyParams>(params)?;
    let result = ctx
        .engine
        .queue_limits()
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_queue_limits_set(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::QueueLimitsSetParams = parse_params(params)?;
    let result = ctx
        .engine
        .set_queue_limits(params)
        .await
        .map_err(|err| map_engine_error(err, &ctx.secrets))?;
    to_value(&result)
}
