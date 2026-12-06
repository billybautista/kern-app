//! Global activity summary and stable ids for terminal feature transitions.

use protocol::{ActivityFeatureSummary, FeatureStatus, FeatureSummary, SystemActivityResult};

use crate::rpc::{RpcContext, map_store_error};
use crate::secrets::SecretRegistry;

pub fn terminal_transition_id(feature: &FeatureSummary) -> Option<String> {
    let status = match feature.status {
        FeatureStatus::Completed => "completed",
        FeatureStatus::Failed => "failed",
        FeatureStatus::Cancelled => "cancelled",
        _ => return None,
    };
    Some(format!("{}:{status}:{}", feature.id, feature.updated_at))
}

pub async fn activity_snapshot(
    ctx: &RpcContext,
) -> Result<SystemActivityResult, protocol::RpcError> {
    let rows = ctx
        .store
        .list_activity_features()
        .await
        .map_err(|err| map_store_error(err, &ctx.secrets))?;
    let mut running_features = Vec::new();
    let mut pending_features = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        if !seen.insert(row.id.clone()) {
            continue;
        }
        let Some(status) = parse_status(&row.status) else {
            continue;
        };
        let summary = ActivityFeatureSummary {
            id: row.id,
            workspace_id: row.workspace_id,
            workspace_name: ctx.secrets.redact(&row.workspace_name),
            readable_id: row.readable_id,
            title: ctx.secrets.redact(&row.title),
            status,
            current_step: row.current_step,
            pending_tasks: row.pending_tasks,
            updated_at: row.updated_at,
        };
        if status == FeatureStatus::Running {
            running_features.push(summary);
        } else if status == FeatureStatus::WaitingForUser || summary.pending_tasks > 0 {
            pending_features.push(summary);
        }
    }
    Ok(SystemActivityResult {
        running_features,
        pending_features,
    })
}

pub fn publish_feature_transition(
    events: &crate::events::EventBus,
    energy: &crate::energy::EnergySupervisor,
    feature: FeatureSummary,
    secrets: &SecretRegistry,
) {
    let running = feature.status == FeatureStatus::Running;
    energy.note_feature_running(&feature.id, running);
    events.publish_activity_changed();
    if let Some(event_id) = terminal_transition_id(&feature) {
        let mut safe = feature;
        safe.title = secrets.redact(&safe.title);
        events.publish_feature_finished(safe, event_id);
    }
}

fn parse_status(status: &str) -> Option<FeatureStatus> {
    serde_json::from_value(serde_json::Value::String(status.to_owned())).ok()
}
