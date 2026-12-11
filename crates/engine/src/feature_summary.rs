//! How features and their Human Tasks are published, and the technical block
//! every step uses when it cannot go on.

use std::str::FromStr;

use kern_core::{FeatureStatus as CoreFeatureStatus, HumanTaskKind};
use protocol::{FeatureStatus, FeatureSummary, HumanTaskItem};
use serde_json::{Value, json};
use store::Feature;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::events::FeatureNotification;

/// Why a task that waited for an answer nobody can give any more is blocked.
pub(crate) const STALE_WAIT_REASON: &str = "Esta task quedó esperando una respuesta que ya no existe (la pregunta se canceló o es de una versión anterior de Kern). Tocá Reanudar para que siga desde donde quedó, o cancelala.";

/// Why a task whose runner stopped without finishing it is interrupted.
pub(crate) const RUNNER_GONE_REASON: &str = "el ejecutor terminó sin terminar la task";

pub(crate) async fn block_feature_with_technical_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &str,
    reason: &str,
) -> Result<(), EngineError> {
    let logical_key = format!("technical:{step}");
    block_feature_with_keyed_technical_task(shared, feature_id, step, &logical_key, reason).await
}

/// Blocks the feature from any live status (including `waiting_for_user`) in one
/// store transaction: pending Human Tasks are cancelled, the feature lands in
/// `blocked`, and the `technical_block` task for `logical_key` is created or reused.
pub(crate) async fn block_feature_with_keyed_technical_task(
    shared: &EngineShared,
    feature_id: &str,
    step: &str,
    logical_key: &str,
    reason: &str,
) -> Result<(), EngineError> {
    let safe_reason = shared.redactor.redact(reason);
    let receipt = shared
        .store
        .block_feature_with_technical_task(
            feature_id,
            step,
            logical_key,
            &safe_reason,
            Some(&shared.redactor),
        )
        .await?;

    for cancelled in receipt.cancelled_tasks {
        shared.events.publish(FeatureNotification::TaskResolved {
            task: task_record_to_protocol(cancelled.task),
            feature_status: core_status_to_protocol(CoreFeatureStatus::Blocked),
            remaining_pending_tasks: 0,
        });
    }
    if receipt.status_changed {
        shared
            .events
            .publish(FeatureNotification::FeatureUpdated(feature_to_summary(
                &receipt.feature,
            )));
    }
    shared
        .events
        .publish(FeatureNotification::TaskCreated(task_record_to_protocol(
            receipt.task,
        )));
    Ok(())
}

pub(crate) fn core_status_to_protocol(status: CoreFeatureStatus) -> FeatureStatus {
    match status {
        CoreFeatureStatus::Running => FeatureStatus::Running,
        CoreFeatureStatus::WaitingForUser => FeatureStatus::WaitingForUser,
        CoreFeatureStatus::Paused => FeatureStatus::Paused,
        CoreFeatureStatus::Blocked => FeatureStatus::Blocked,
        CoreFeatureStatus::Interrupted => FeatureStatus::Interrupted,
        CoreFeatureStatus::Completed => FeatureStatus::Completed,
        CoreFeatureStatus::Failed => FeatureStatus::Failed,
        CoreFeatureStatus::Cancelled => FeatureStatus::Cancelled,
    }
}

pub(crate) fn feature_to_summary(feature: &Feature) -> FeatureSummary {
    let status = CoreFeatureStatus::from_str(&feature.status)
        .map(core_status_to_protocol)
        .unwrap_or(FeatureStatus::Running);
    FeatureSummary {
        id: feature.id.clone(),
        workspace_id: feature.workspace_id.clone(),
        readable_id: feature.readable_id.clone(),
        title: feature.title.clone(),
        status,
        current_step: feature.current_step.clone(),
        created_at: feature.created_at.clone(),
        updated_at: feature.updated_at.clone(),
    }
}

pub(crate) fn task_record_to_protocol(record: store::HumanTaskRecord) -> HumanTaskItem {
    let kind = match record.kind {
        HumanTaskKind::Question => protocol::HumanTaskKind::Question,
        HumanTaskKind::Approval => protocol::HumanTaskKind::Approval,
        HumanTaskKind::Permission => protocol::HumanTaskKind::Permission,
        HumanTaskKind::MissingSetup => protocol::HumanTaskKind::MissingSetup,
        HumanTaskKind::ManualVerification => protocol::HumanTaskKind::ManualVerification,
        HumanTaskKind::DeliveryApproval => protocol::HumanTaskKind::DeliveryApproval,
        HumanTaskKind::TechnicalBlock => protocol::HumanTaskKind::TechnicalBlock,
    };
    let status = match record.status {
        kern_core::HumanTaskStatus::Pending => protocol::HumanTaskStatus::Pending,
        kern_core::HumanTaskStatus::Resolved => protocol::HumanTaskStatus::Resolved,
        kern_core::HumanTaskStatus::Cancelled => protocol::HumanTaskStatus::Cancelled,
    };
    HumanTaskItem {
        id: record.id,
        feature_id: record.feature_id,
        step: record.step,
        kind,
        title: record.title,
        instructions_md: record.instructions_md,
        options: record
            .options
            .into_iter()
            .map(|o| protocol::HumanTaskOption {
                id: o.id,
                label: o.label,
                description: o.description,
            })
            .collect(),
        expected_response: record.expected_response,
        status,
        response: record.response.map(|r| protocol::HumanTaskResponse {
            selected_option: r.selected_option,
            text: r.text,
            data: r.data,
        }),
        created_at: record.created_at,
        resolved_at: record.resolved_at,
        blocking: record.blocking,
    }
}

pub(crate) fn delivery_proposal_json(repos: &[Value]) -> Value {
    json!({ "repos": repos })
}
