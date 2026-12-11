//! JSON-RPC handlers for `team.*` and `project.agent_rules.*`.

use protocol::{
    ModelRef, ProjectAgentRulesResult, ProjectAgentRulesSetParams, ProjectIdParams, RpcError,
    TeamAgent, TeamDeleteAgentParams, TeamListParams, TeamResult, TeamRole, TeamSaveAgentParams,
};
use serde_json::Value;
use store::{ModelRefRecord, StoreError, TeamAgentInput, TeamAgentRecord};

use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};

/// The same bounds as the rules of a workflow step.
const MAX_RULES: usize = 20;
const MAX_RULE_CHARS: usize = 600;

fn store_error(err: StoreError, ctx: &RpcContext) -> RpcError {
    map_store_error(err, &ctx.secrets)
}

/// Trims, drops empty rules and redacts secrets. Rules end up in prompts.
fn clean_rules(rules: &[String], ctx: &RpcContext) -> Result<Vec<String>, RpcError> {
    let rules: Vec<String> = rules
        .iter()
        .map(|rule| rule.trim())
        .filter(|rule| !rule.is_empty())
        .map(|rule| ctx.secrets.redact(rule))
        .collect();
    if rules.len() > MAX_RULES {
        return Err(RpcError::invalid_params(format!(
            "at most {MAX_RULES} rules per agent"
        )));
    }
    if rules
        .iter()
        .any(|rule| rule.chars().count() > MAX_RULE_CHARS)
    {
        return Err(RpcError::invalid_params(format!(
            "a rule has at most {MAX_RULE_CHARS} characters"
        )));
    }
    Ok(rules)
}

pub(crate) fn team_agent(record: TeamAgentRecord) -> Option<TeamAgent> {
    Some(TeamAgent {
        role: TeamRole::parse(&record.role)?,
        id: record.id,
        name: record.name,
        specialty: record.specialty,
        rules: record.rules,
        model_chain: record
            .model_chain
            .into_iter()
            .map(|model| ModelRef {
                provider_id: model.provider,
                model_id: model.model,
            })
            .collect(),
    })
}

async fn team(workspace_id: &str, ctx: &RpcContext) -> Result<Value, RpcError> {
    let agents = ctx
        .store
        .list_workspace_agents(workspace_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .filter_map(team_agent)
        .collect();
    to_value(&TeamResult { agents })
}

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TeamListParams = parse_params(params)?;
    team(&params.workspace_id, ctx).await
}

pub async fn handle_save_agent(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: TeamSaveAgentParams = parse_params(params)?;
    let input = TeamAgentInput {
        id: params.agent_id,
        name: ctx.secrets.redact(&params.name),
        role: params.role.as_str().to_owned(),
        specialty: ctx.secrets.redact(&params.specialty),
        rules: clean_rules(&params.rules, ctx)?,
        model_chain: params
            .model_chain
            .into_iter()
            .map(|model| ModelRefRecord {
                provider: model.provider_id,
                model: model.model_id.filter(|id| !id.trim().is_empty()),
            })
            .collect(),
    };
    ctx.store
        .save_workspace_agent(&params.workspace_id, input)
        .await
        .map_err(|err| store_error(err, ctx))?;
    team(&params.workspace_id, ctx).await
}

pub async fn handle_delete_agent(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: TeamDeleteAgentParams = parse_params(params)?;
    ctx.store
        .delete_workspace_agent(&params.workspace_id, &params.agent_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    team(&params.workspace_id, ctx).await
}

async fn project_rules(project_id: &str, ctx: &RpcContext) -> Result<Value, RpcError> {
    let rules = ctx
        .store
        .list_project_agent_rules(project_id)
        .await
        .map_err(|err| store_error(err, ctx))?
        .into_iter()
        .collect();
    to_value(&ProjectAgentRulesResult { rules })
}

pub async fn handle_project_rules_get(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ProjectIdParams = parse_params(params)?;
    ctx.store
        .get_project(&params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    project_rules(&params.project_id, ctx).await
}

pub async fn handle_project_rules_set(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: ProjectAgentRulesSetParams = parse_params(params)?;
    let project = ctx
        .store
        .get_project(&params.project_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    let agent = ctx
        .store
        .get_workspace_agent(&params.agent_id)
        .await
        .map_err(|err| store_error(err, ctx))?;
    if agent.workspace_id != project.workspace_id {
        return Err(RpcError::invalid_params(
            "the agent is not in this project's workspace",
        ));
    }
    let rules = clean_rules(&params.rules, ctx)?;
    ctx.store
        .set_project_agent_rules(&params.project_id, &params.agent_id, &rules)
        .await
        .map_err(|err| store_error(err, ctx))?;
    project_rules(&params.project_id, ctx).await
}
