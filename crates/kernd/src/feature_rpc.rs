//! JSON-RPC handlers for `feature.*` and `feature.brief*` methods, plus the
//! `EngineEvents` adapter over `EventBus`.

use std::path::Path;

use engine::{EngineError, EngineEvents, FeatureNotification};
use protocol::{
    FeatureApplyWorkflowParams, FeatureBriefApproveParams, FeatureBriefMessageParams,
    FeatureBriefMessageResult, FeatureBriefParams, FeatureBriefVersionsResult, FeatureCancelParams,
    FeatureCreateParams, FeatureFindingsParams, FeatureIdParams, FeatureListParams,
    FeatureListResult, FeatureReasonParams, FeatureRejectCriterionParams, FeatureReportParams,
    FeatureRequestChangeParams, FeatureRevisionParams, FeatureUpdatedParams, RpcError,
    ServerNotification, Topic,
};
use serde_json::{Value, json};

use crate::activity::publish_feature_transition;
use crate::energy::EnergySupervisor;
use crate::events::EventBus;
use crate::rpc::{RpcContext, map_store_error, parse_params, to_value};
use crate::secrets::{SecretRegistry, redact_task_item};
use crate::workflow_rpc::validate_template_slug;

/// Bridges `crates/engine` notifications onto `kernd`'s [`EventBus`] with redaction.
#[derive(Debug, Clone)]
pub struct BusEngineEvents {
    events: EventBus,
    secrets: SecretRegistry,
    energy: std::sync::Arc<EnergySupervisor>,
    /// Where a plan that came out as one task goes: `(chat id, task)`.
    solo_tasks: Option<tokio::sync::mpsc::UnboundedSender<(String, String)>>,
}

impl BusEngineEvents {
    pub fn new(
        events: EventBus,
        secrets: SecretRegistry,
        energy: std::sync::Arc<EnergySupervisor>,
    ) -> Self {
        Self {
            events,
            secrets,
            energy,
            solo_tasks: None,
        }
    }

    /// Sends the tasks a plan hands back to its chat through `sender`.
    pub fn with_solo_tasks(
        mut self,
        sender: tokio::sync::mpsc::UnboundedSender<(String, String)>,
    ) -> Self {
        self.solo_tasks = Some(sender);
        self
    }
}

impl EngineEvents for BusEngineEvents {
    fn publish(&self, notification: FeatureNotification) {
        match notification {
            FeatureNotification::FeatureEvent(mut params) => {
                params.payload = self.secrets.redact_json(&params.payload);
                let topic = Topic::Feature(params.feature_id.clone());
                self.events
                    .publish(vec![topic], ServerNotification::FeatureEvent(params));
            }
            FeatureNotification::TurnActivity(params) => {
                let topics = params.feature_id.clone().map(Topic::Feature);
                self.events.publish(
                    topics.into_iter().collect(),
                    ServerNotification::TurnActivity(params),
                );
            }
            FeatureNotification::TurnIdle(params) => {
                let topics = params.feature_id.clone().map(Topic::Feature);
                self.events.publish(
                    topics.into_iter().collect(),
                    ServerNotification::TurnIdle(params),
                );
            }
            FeatureNotification::FeatureUpdated(mut feature) => {
                feature.title = self.secrets.redact(&feature.title);
                let topic = Topic::Feature(feature.id.clone());
                publish_feature_transition(
                    &self.events,
                    &self.energy,
                    feature.clone(),
                    &self.secrets,
                );
                self.events.publish(
                    vec![topic],
                    ServerNotification::FeatureUpdated(FeatureUpdatedParams { feature }),
                );
            }
            FeatureNotification::SoloTaskForChat { chat_id, task } => {
                if let Some(sender) = &self.solo_tasks {
                    let _ = sender.send((chat_id, task));
                }
            }
            FeatureNotification::ThreadPlanChanged => {
                self.events.publish_activity_changed();
            }
            FeatureNotification::TaskCreated(task) => {
                self.events
                    .publish_task_created(redact_task_item(task, &self.secrets));
                self.events.publish_activity_changed();
            }
            FeatureNotification::TaskResolved {
                task,
                feature_status,
                remaining_pending_tasks,
            } => {
                self.events.publish_task_resolved(
                    redact_task_item(task, &self.secrets),
                    feature_status,
                    remaining_pending_tasks,
                );
                self.events.publish_activity_changed();
            }
        }
    }
}

pub fn map_engine_error(err: EngineError, secrets: &SecretRegistry) -> RpcError {
    match err {
        EngineError::NotFound(msg) => RpcError::not_found(secrets.redact(&msg)),
        EngineError::InvalidState(msg) => RpcError::invalid_state(secrets.redact(&msg)),
        EngineError::WorkflowInvalid(errors) => {
            RpcError::workflow_invalid("el workflow YAML no es válido")
                .with_data(json!({ "errors": errors }))
        }
        EngineError::FeatureNotReady(msg) => RpcError::feature_not_ready(secrets.redact(&msg)),
        EngineError::BriefVersionStale(msg) => RpcError::brief_version_stale(secrets.redact(&msg)),
        EngineError::InvalidInput(msg) => RpcError::invalid_params(secrets.redact(&msg)),
        EngineError::Store(e) => map_store_error(e, secrets),
        other => RpcError::internal_error(secrets.redact(&other.to_string())),
    }
}

pub async fn handle_create(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureCreateParams = parse_params(params)?;
    let detail = ctx
        .engine
        .create_feature(params)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_apply_workflow(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let mut params: FeatureApplyWorkflowParams = parse_params(params)?;

    // If a templateId is given and is not a built-in template, resolve it from the
    // feature project's `.kern/workflows/<slug>.yaml` files.
    if params.yaml.is_none()
        && let Some(ref tid) = params.template_id
        && engine::find_builtin_template(tid).is_none()
    {
        let slug = validate_template_slug(tid)?;
        let repos = ctx
            .store
            .feature_workspace(&params.feature_id)
            .await
            .map_err(|e| map_store_error(e, &ctx.secrets))?
            .repositories;
        let found_yaml = tokio::task::spawn_blocking(move || {
            for repo in repos {
                let candidate = Path::new(&repo.path)
                    .join(".kern")
                    .join("workflows")
                    .join(format!("{slug}.yaml"));
                if candidate.is_file()
                    && let Ok(content) = std::fs::read_to_string(&candidate)
                {
                    return Some(content);
                }
            }
            None
        })
        .await
        .map_err(|e| RpcError::internal_error(e.to_string()))?;

        if let Some(yaml) = found_yaml {
            params.yaml = Some(yaml);
            params.template_id = None;
        }
    }

    let detail = ctx
        .engine
        .apply_workflow(params)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_start(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let detail = ctx
        .engine
        .start_feature(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_set_size(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: protocol::FeatureSetSizeParams = parse_params(params)?;
    let detail = ctx
        .engine
        .set_task_size(params)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_pause(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let detail = ctx
        .engine
        .pause_feature(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_resume(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let detail = ctx
        .engine
        .resume_feature(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_cancel(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureCancelParams = parse_params(params)?;
    let detail = ctx
        .engine
        .cancel_feature(&params.feature_id, params.reason)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_get(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let detail = ctx
        .engine
        .get_feature(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_set_task_model(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::FeatureSetTaskModelParams = parse_params(params)?;
    let result = ctx
        .engine
        .set_task_model(params)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_planned_tasks(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .planned_tasks(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_list(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureListParams = parse_params(params)?;
    let features = ctx
        .engine
        .list_features(&params.workspace_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&FeatureListResult { features })
}

pub async fn handle_brief(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureBriefParams = parse_params(params)?;
    let brief = ctx
        .engine
        .get_brief(&params.feature_id, params.version)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&brief)
}

pub async fn handle_brief_versions(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let versions = ctx
        .engine
        .list_brief_versions(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&FeatureBriefVersionsResult { versions })
}

pub async fn handle_brief_message(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureBriefMessageParams = parse_params(params)?;
    ctx.engine
        .brief_message(&params.feature_id, params.text)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&FeatureBriefMessageResult { accepted: true })
}

pub async fn handle_brief_approve(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureBriefApproveParams = parse_params(params)?;
    let brief = ctx
        .engine
        .brief_approve(&params.feature_id, params.version)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&brief)
}

pub async fn handle_suggest_workflow(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureIdParams = parse_params(params)?;
    let result = ctx
        .engine
        .suggest_workflow(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_update_workflow_draft(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::FeatureUpdateWorkflowDraftParams = parse_params(params)?;
    let result = ctx
        .engine
        .update_workflow_draft(params)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_browser_install(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    parse_params::<protocol::methods::EmptyParams>(params)?;
    let result = ctx
        .engine
        .install_browser()
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_test_users_set(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::WorkspaceTestUsersSetParams = parse_params(params)?;
    let variables: Vec<(String, String)> = params
        .variables
        .into_iter()
        .map(|item| (item.name, item.value))
        .collect();
    let names = ctx
        .engine
        .set_test_users(&params.workspace_id, &variables)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&protocol::WorkspaceTestUserNamesResult { names })
}

pub async fn handle_test_users_list(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::WorkspaceTestUsersListParams = parse_params(params)?;
    let names = ctx
        .engine
        .list_test_user_names(&params.workspace_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&protocol::WorkspaceTestUserNamesResult { names })
}

pub async fn handle_test_users_remove(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: protocol::WorkspaceTestUsersRemoveParams = parse_params(params)?;
    let names = ctx
        .engine
        .remove_test_user_names(&params.workspace_id, &params.names)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&protocol::WorkspaceTestUserNamesResult { names })
}

pub async fn handle_findings(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureFindingsParams = parse_params(params)?;
    let result = ctx
        .engine
        .feature_findings(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_report(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureReportParams = parse_params(params)?;
    let result = ctx
        .engine
        .feature_report(&params.feature_id)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&result)
}

pub async fn handle_confirm_manual(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureRevisionParams = parse_params(params)?;
    let detail = ctx
        .engine
        .confirm_manual(&params.feature_id, params.revision)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_reject_criterion(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureRejectCriterionParams = parse_params(params)?;
    let detail = ctx
        .engine
        .reject_criterion(
            &params.feature_id,
            params.revision,
            &params.criterion_id,
            &params.reason,
        )
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_request_change(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureRequestChangeParams = parse_params(params)?;
    let detail = ctx
        .engine
        .request_change(
            &params.feature_id,
            params.revision,
            &params.description,
            params.repo_id.as_deref(),
        )
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_complete_as_is(
    params: Option<Value>,
    ctx: &RpcContext,
) -> Result<Value, RpcError> {
    let params: FeatureReasonParams = parse_params(params)?;
    let detail = ctx
        .engine
        .complete_as_is(&params.feature_id, params.revision, &params.reason)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}

pub async fn handle_reopen(params: Option<Value>, ctx: &RpcContext) -> Result<Value, RpcError> {
    let params: FeatureReasonParams = parse_params(params)?;
    let detail = ctx
        .engine
        .reopen_feature(&params.feature_id, params.revision, &params.reason)
        .await
        .map_err(|e| map_engine_error(e, &ctx.secrets))?;
    to_value(&detail)
}
