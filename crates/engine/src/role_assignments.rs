//! Resolves the Setter of a feature from the PM of the workspace team.
//!
//! The assignment is snapshotted onto the feature so a later change to the
//! team does not swap the provider of a session that already started.

use std::sync::Arc;

use agents::AgentProvider;
use store::{Feature, FeatureRoleAssignment};

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

/// Persists the Setter provider chosen for a new feature: the one configured
/// on the daemon, else the first model of the team's PM when its provider is
/// registered, else the default Setter.
///
/// Features created before assignments existed have no row and keep using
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
    // A Setter provider configured on the daemon overrides the team.
    let configured = shared
        .setter_provider
        .as_deref()
        .filter(|id| shared.providers.get(id).is_some());
    let team = crate::team_workflow::load(shared, &feature.workspace_id, None).await?;
    let pm_model = team
        .pm()
        .and_then(|pm| pm.model_chain.first())
        .filter(|model| shared.providers.get(&model.provider).is_some());
    let (provider_id, model_id) = if let Some(id) = configured {
        (id.to_owned(), None)
    } else if let Some(model) = pm_model {
        (model.provider.clone(), model.model.clone())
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

/// Provider and model for the Setter of one feature.
///
/// An existing session wins over a newer team change so resuming does not
/// switch agents.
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
