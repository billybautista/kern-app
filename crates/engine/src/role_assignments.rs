//! Resolves workspace role settings onto the Setter and built-in templates.
//!
//! Effective assignments are snapshotted onto the feature so a later settings
//! change does not swap the provider of a session that already started.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use agents::AgentProvider;
use store::{Feature, FeatureRoleAssignment, RoleSettingRecord};

use crate::builtin_templates::builtin_templates;
use crate::engine_handle::EngineShared;
use crate::error::EngineError;
use crate::workflow_model::{AgentPermission, Deliverable, Workflow};
use crate::workflow_validate::parse_and_validate_workflow;

/// Role ids that built-in templates require to stay read-only.
pub fn read_only_builtin_roles() -> BTreeSet<String> {
    let mut ids = BTreeSet::from(["setter".to_owned()]);
    for template in builtin_templates() {
        let Ok(workflow) = parse_and_validate_workflow(&template.yaml, None) else {
            continue;
        };
        for agent in workflow.agents {
            if agent.id == "setter" || agent.deliverable.requires_read_only() {
                ids.insert(agent.id);
            }
        }
    }
    ids
}

/// Overlays workspace preferences onto a built-in workflow.
///
/// Omitted roles keep the template provider, model and permission. A write
/// permission is ignored for roles whose deliverable must stay read-only.
pub fn overlay_role_settings(workflow: &mut Workflow, settings: &[RoleSettingRecord]) {
    let by_id: BTreeMap<&str, &RoleSettingRecord> = settings
        .iter()
        .map(|setting| (setting.role_id.as_str(), setting))
        .collect();
    for agent in &mut workflow.agents {
        let Some(setting) = by_id.get(agent.id.as_str()) else {
            continue;
        };
        agent.provider.clone_from(&setting.provider_id);
        if setting.model_id.is_some() {
            agent.model.clone_from(&setting.model_id);
        }
        if let Some(permission) = setting.permissions.as_deref() {
            apply_permission(
                agent.id.as_str(),
                agent.deliverable,
                permission,
                &mut agent.permissions,
            );
        }
    }
}

fn apply_permission(
    role_id: &str,
    deliverable: Deliverable,
    permission: &str,
    target: &mut AgentPermission,
) {
    let protected = role_id == "setter" || deliverable.requires_read_only();
    match permission {
        "read" => *target = AgentPermission::Read,
        "write" if !protected => *target = AgentPermission::Write,
        _ => {}
    }
}

/// Persists the Setter provider chosen for a new feature.
///
/// Features created before role settings existed have no row and keep using
/// the provider already stored on their agent session.
pub(crate) async fn snapshot_setter_assignment(
    shared: &EngineShared,
    feature: &Feature,
) -> Result<(), EngineError> {
    if shared
        .store
        .get_feature_role_assignment(&feature.id, "setter")
        .await?
        .is_some()
    {
        return Ok(());
    }
    let setting = shared
        .store
        .get_workspace_role_setting(&feature.workspace_id, "setter")
        .await?;
    let (provider_id, model_id) = if let Some(setting) = setting {
        (setting.provider_id, setting.model_id)
    } else if let Ok(provider) = shared.resolve_setter_provider() {
        (provider.id().to_owned(), None)
    } else {
        return Ok(());
    };
    shared
        .store
        .upsert_feature_role_assignment(FeatureRoleAssignment {
            feature_id: feature.id.clone(),
            role_id: "setter".to_owned(),
            provider_id,
            model_id,
            permissions: Some("read".to_owned()),
        })
        .await?;
    Ok(())
}

pub(crate) async fn persist_workflow_assignments(
    shared: &EngineShared,
    feature_id: &str,
    workflow: &Workflow,
) -> Result<(), EngineError> {
    for agent in &workflow.agents {
        let permissions = match agent.permissions {
            AgentPermission::Read => "read",
            AgentPermission::Write => "write",
        };
        shared
            .store
            .upsert_feature_role_assignment(FeatureRoleAssignment {
                feature_id: feature_id.to_owned(),
                role_id: agent.id.clone(),
                provider_id: agent.provider.clone(),
                model_id: agent.model.clone(),
                permissions: Some(permissions.to_owned()),
            })
            .await?;
    }
    Ok(())
}

/// Provider and model for the Setter of one feature.
///
/// An existing session wins over a newer workspace preference so resuming
/// does not switch agents.
pub(crate) async fn resolve_feature_setter(
    shared: &EngineShared,
    feature_id: &str,
) -> Result<(Arc<dyn AgentProvider>, Option<String>), EngineError> {
    let saved = shared
        .store
        .get_feature_role_assignment(feature_id, "setter")
        .await?;
    if let Some(existing) = shared
        .store
        .get_agent_session(feature_id, "setter", "workspace")
        .await?
        && let Some(provider) = shared.providers.get(&existing.provider)
    {
        let model = saved.as_ref().and_then(|row| row.model_id.clone());
        return Ok((provider, model));
    }
    if let Some(saved) = saved {
        let provider = shared.providers.get(&saved.provider_id).ok_or_else(|| {
            EngineError::InvalidState(format!(
                "el proveedor '{}' del Setter no está registrado",
                saved.provider_id
            ))
        })?;
        return Ok((provider, saved.model_id));
    }
    let provider = shared.resolve_setter_provider()?;
    Ok((provider, None))
}
