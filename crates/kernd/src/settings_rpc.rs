//! JSON-RPC handlers for workspace role settings.
//!
//! Validation runs before the replace transaction, so an invalid provider,
//! model or read-only permission leaves the previous rows untouched.

use std::collections::BTreeMap;

use protocol::{
    RolePermission, RoleSetting, RpcError, SettingsGetParams, SettingsResult, SettingsUpdateParams,
};
use serde_json::Value;
use store::RoleSettingRecord;

use crate::feature_rpc::map_engine_error;
use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

pub async fn handle_get(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: SettingsGetParams = parse_params(params)?;
    let roles = ctx
        .store
        .list_workspace_role_settings(&params.workspace_id)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    to_value(&SettingsResult {
        roles: records_to_map(roles)?,
    })
}

pub async fn handle_update(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: SettingsUpdateParams = parse_params(params)?;
    let protected = engine::read_only_builtin_roles();
    let mut records = Vec::with_capacity(params.roles.len());
    for (role_id, setting) in &params.roles {
        validate_role_id(role_id)?;
        let provider = ctx.providers.get(&setting.provider_id).ok_or_else(|| {
            RpcError::invalid_params(format!(
                "provider '{}' is not registered",
                setting.provider_id
            ))
        })?;
        if let Some(model_id) = &setting.model_id
            && (model_id.trim().is_empty()
                || !provider.models().iter().any(|model| model.id == *model_id))
        {
            return Err(RpcError::invalid_params(format!(
                "model '{model_id}' is not offered by provider '{}'",
                setting.provider_id
            )));
        }
        if setting.permissions == Some(RolePermission::Write) && protected.contains(role_id) {
            return Err(RpcError::invalid_state(format!(
                "role '{role_id}' must stay read-only"
            )));
        }
        records.push(RoleSettingRecord {
            role_id: role_id.clone(),
            provider_id: setting.provider_id.clone(),
            model_id: setting.model_id.clone(),
            permissions: setting.permissions.map(permission_name).map(str::to_owned),
        });
    }

    let saved = ctx
        .store
        .replace_workspace_role_settings(&params.workspace_id, &records)
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    to_value(&SettingsResult {
        roles: records_to_map(saved)?,
    })
}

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

fn validate_role_id(role_id: &str) -> Result<(), RpcError> {
    if role_id.is_empty()
        || !role_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(RpcError::invalid_params(
            "role id must contain only letters, digits, '_' or '-'",
        ));
    }
    Ok(())
}

fn permission_name(permission: RolePermission) -> &'static str {
    match permission {
        RolePermission::Read => "read",
        RolePermission::Write => "write",
    }
}

fn records_to_map(
    records: Vec<RoleSettingRecord>,
) -> Result<BTreeMap<String, RoleSetting>, RpcError> {
    let mut roles = BTreeMap::new();
    for record in records {
        let permissions = match record.permissions.as_deref() {
            None => None,
            Some("read") => Some(RolePermission::Read),
            Some("write") => Some(RolePermission::Write),
            Some(other) => {
                return Err(RpcError::internal_error(format!(
                    "stored role permission '{other}' is invalid"
                )));
            }
        };
        roles.insert(
            record.role_id,
            RoleSetting {
                provider_id: record.provider_id,
                model_id: record.model_id,
                permissions,
            },
        );
    }
    Ok(roles)
}
