//! JSON-RPC handlers for `chat.*` methods, delegating to [`crate::chat::ChatService`].

use protocol::{
    ChatArchiveParams, ChatChangesParams, ChatCreateParams, ChatGetParams, ChatInterruptParams,
    ChatListParams, ChatRespondParams, ChatSendParams, ChatSteerParams, RpcError,
};
use serde_json::Value;

use crate::rpc::{RpcContext, parse_params, to_value};

pub async fn handle_create(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatCreateParams = parse_params(params)?;
    let summary = ctx.chats.create(params).await?;
    to_value(&summary)
}

pub async fn handle_send(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatSendParams = parse_params(params)?;
    let res = ctx.chats.send(params).await?;
    to_value(&res)
}

pub async fn handle_steer(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatSteerParams = parse_params(params)?;
    let res = ctx.chats.steer(params).await?;
    to_value(&res)
}

pub async fn handle_interrupt(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatInterruptParams = parse_params(params)?;
    let res = ctx.chats.interrupt(params).await?;
    to_value(&res)
}

pub async fn handle_respond(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatRespondParams = parse_params(params)?;
    let res = ctx.chats.respond(params).await?;
    to_value(&res)
}

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatListParams = parse_params(params)?;
    let res = ctx.chats.list(params).await?;
    to_value(&res)
}

pub async fn handle_get(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatGetParams = parse_params(params)?;
    let res = ctx.chats.get(params).await?;
    to_value(&res)
}

pub async fn handle_changes(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatChangesParams = parse_params(params)?;
    let res = ctx.chats.changes(params).await?;
    to_value(&res)
}

pub async fn handle_archive(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: ChatArchiveParams = parse_params(params)?;
    let res = ctx.chats.archive(params).await?;
    to_value(&res)
}
