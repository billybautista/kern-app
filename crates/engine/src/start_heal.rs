//! A task blocked because no provider could start gets another try by itself
//! when something may have fixed it: `kernd` started again (a new version, a
//! new `PATH`) or what the providers say about themselves changed (one was
//! installed or logged in). Each task gets a few such tries per run of
//! `kernd`; after them it waits for the user like any other block.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use agents::ProviderEntry;
use kern_core::HumanTaskKind;

use crate::engine_handle::EngineShared;
use crate::error::EngineError;

/// Logical key of the block of a step whose agent could not start, followed
/// by `:{step}`.
pub(crate) const START_BLOCK_KEY: &str = "technical:start";

/// Tries per task and run of `kernd` before only the user can resume it.
pub const MAX_AUTO_RETRIES: u32 = 3;

#[derive(Default)]
struct HealState {
    retries: HashMap<String, u32>,
    /// What the providers said last time they were looked at.
    providers: Option<String>,
}

#[derive(Clone, Default)]
pub(crate) struct StartHeal {
    state: Arc<Mutex<HealState>>,
}

impl StartHeal {
    fn lock(&self) -> MutexGuard<'_, HealState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Spends one of the feature's tries; false when none is left.
    pub(crate) fn take_retry(&self, feature_id: &str) -> bool {
        let mut state = self.lock();
        let used = state.retries.entry(feature_id.to_owned()).or_default();
        if *used >= MAX_AUTO_RETRIES {
            return false;
        }
        *used += 1;
        true
    }

    /// Records what the providers say now. True when it differs from what they
    /// said last time; the first look only remembers it.
    pub(crate) fn providers_changed(&self, fingerprint: String) -> bool {
        let mut state = self.lock();
        let changed = state
            .providers
            .as_ref()
            .is_some_and(|previous| *previous != fingerprint);
        state.providers = Some(fingerprint);
        changed
    }
}

/// Whether a pending technical block says its agent could not start. Blocks
/// written before the start key existed are recognized by their text.
pub(crate) fn is_start_block(logical_key: Option<&str>, instructions: &str) -> bool {
    if logical_key.is_some_and(|key| key.starts_with(START_BLOCK_KEY)) {
        return true;
    }
    instructions.starts_with("Error interno del ejecutor:")
        && (instructions.contains("failed to spawn process")
            || instructions.contains("Failed to start"))
}

/// Which providers are installed and logged in, in a stable order.
pub(crate) fn fingerprint(entries: &[ProviderEntry]) -> String {
    let mut parts: Vec<String> = entries
        .iter()
        .map(|entry| {
            format!(
                "{}:{}:{:?}",
                entry.id, entry.status.installed, entry.status.authenticated
            )
        })
        .collect();
    parts.sort();
    parts.join(";")
}

/// The blocked features whose block is an agent that could not start.
pub(crate) async fn start_blocked(shared: &EngineShared) -> Result<Vec<String>, EngineError> {
    let mut found = Vec::new();
    for feature in shared.store.list_non_terminal_features().await? {
        if feature.status != "blocked" {
            continue;
        }
        let blocks = shared
            .store
            .list_pending_tasks_by_kind(&feature.id, HumanTaskKind::TechnicalBlock)
            .await?;
        if blocks
            .iter()
            .any(|block| is_start_block(block.logical_key.as_deref(), &block.instructions_md))
        {
            found.push(feature.id);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_blocks_are_known_by_their_key_or_their_old_text() {
        assert!(is_start_block(
            Some("technical:start:developer"),
            "Dev no pudo arrancar"
        ));
        assert!(is_start_block(
            Some("technical:engine"),
            "Error interno del ejecutor: failed to spawn process 'claude': No such file or directory (os error 2)"
        ));
        assert!(is_start_block(
            None,
            "Error interno del ejecutor: json-rpc error -32603: Failed to start Antigravity: bind: operation not permitted"
        ));
        assert!(!is_start_block(
            Some("technical:functional_tests"),
            "El paso 'functional_tests' repitió el mismo fallo y agotó el tope de 2 ciclos."
        ));
        assert!(!is_start_block(
            Some("technical:dependencies:web"),
            "La instalación de dependencias de 'web' falló"
        ));
    }

    #[test]
    fn each_task_gets_a_few_tries_and_no_more() {
        let heal = StartHeal::default();
        for _ in 0..MAX_AUTO_RETRIES {
            assert!(heal.take_retry("f1"));
        }
        assert!(!heal.take_retry("f1"));
        assert!(heal.take_retry("f2"), "tries are counted per task");
    }

    #[test]
    fn only_a_change_after_the_first_look_counts() {
        let heal = StartHeal::default();
        assert!(!heal.providers_changed("claude:false".to_owned()));
        assert!(!heal.providers_changed("claude:false".to_owned()));
        assert!(heal.providers_changed("claude:true".to_owned()));
    }
}
