//! The models Kern knows: tier, capabilities and the kinds of task each one is
//! recommended for. It ships built in, the user can adjust it, and it is
//! crossed with what is installed and logged in before anything is assigned.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::task_traits::TaskKind;

/// How much a model can do, from the cheapest to the most capable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Fast,
    Balanced,
    Top,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelCapabilities {
    pub structured_output: bool,
    pub long_context: bool,
    pub images: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub provider: String,
    pub model: String,
    pub tier: ModelTier,
    #[serde(default)]
    pub capabilities: ModelCapabilities,
    /// Kinds of task this model is a good choice for. Empty means any.
    #[serde(default)]
    pub recommended_for: Vec<TaskKind>,
}

impl ModelEntry {
    pub fn suits(&self, kind: TaskKind) -> bool {
        self.recommended_for.is_empty() || self.recommended_for.contains(&kind)
    }
}

/// What `providers.list` says about one provider, reduced to what the catalog
/// needs. `models` empty means the provider did not list its models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAvailability {
    pub provider: String,
    pub installed: bool,
    pub authenticated: bool,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelCatalog {
    entries: Vec<ModelEntry>,
}

const ALL_KINDS: &[TaskKind] = &[];
const CODE_KINDS: &[TaskKind] = &[TaskKind::Backend, TaskKind::Frontend, TaskKind::Tests];

fn entry(
    provider: &str,
    model: &str,
    tier: ModelTier,
    capabilities: ModelCapabilities,
    recommended_for: &[TaskKind],
) -> ModelEntry {
    ModelEntry {
        provider: provider.to_owned(),
        model: model.to_owned(),
        tier,
        capabilities,
        recommended_for: recommended_for.to_vec(),
    }
}

impl ModelCatalog {
    pub fn new(entries: Vec<ModelEntry>) -> Self {
        Self { entries }
    }

    /// The catalog that ships with Kern.
    pub fn builtin() -> Self {
        let full = ModelCapabilities {
            structured_output: true,
            long_context: true,
            images: true,
        };
        let text = ModelCapabilities {
            structured_output: true,
            long_context: false,
            images: false,
        };
        let hard = &[
            TaskKind::Migration,
            TaskKind::Infra,
            TaskKind::Research,
            TaskKind::Backend,
        ];
        Self::new(vec![
            entry("claude", "opus", ModelTier::Top, full, hard),
            entry("claude", "sonnet", ModelTier::Balanced, full, CODE_KINDS),
            entry(
                "claude",
                "haiku",
                ModelTier::Fast,
                text,
                &[TaskKind::Docs, TaskKind::Tests],
            ),
            entry("codex", "gpt-6.2-sol", ModelTier::Top, full, hard),
            entry("codex", "gpt-6-luna", ModelTier::Balanced, text, CODE_KINDS),
            entry("cursor", "claude-opus-5-5", ModelTier::Top, full, hard),
            entry("cursor", "grok-4.7", ModelTier::Balanced, text, ALL_KINDS),
        ])
    }

    pub fn entries(&self) -> &[ModelEntry] {
        &self.entries
    }

    /// Applies the user's adjustments: an entry for a provider and model that
    /// already exists replaces it, any other is added.
    #[must_use]
    pub fn with_overrides(mut self, overrides: Vec<ModelEntry>) -> Self {
        for adjusted in overrides {
            match self
                .entries
                .iter_mut()
                .find(|entry| entry.provider == adjusted.provider && entry.model == adjusted.model)
            {
                Some(existing) => *existing = adjusted,
                None => self.entries.push(adjusted),
            }
        }
        self
    }

    /// The models that can run now: their provider is installed and logged in
    /// and, when the provider lists its models, the model is one of them.
    pub fn available(&self, providers: &[ProviderAvailability]) -> Vec<&ModelEntry> {
        let by_id: HashMap<&str, &ProviderAvailability> = providers
            .iter()
            .map(|provider| (provider.provider.as_str(), provider))
            .collect();
        self.entries
            .iter()
            .filter(|entry| {
                by_id.get(entry.provider.as_str()).is_some_and(|provider| {
                    provider.installed
                        && provider.authenticated
                        && (provider.models.is_empty() || provider.models.contains(&entry.model))
                })
            })
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn provider(
        id: &str,
        installed: bool,
        authenticated: bool,
        models: &[&str],
    ) -> ProviderAvailability {
        ProviderAvailability {
            provider: id.to_owned(),
            installed,
            authenticated,
            models: models.iter().map(|model| (*model).to_owned()).collect(),
        }
    }

    fn names(models: &[&ModelEntry]) -> Vec<String> {
        models
            .iter()
            .map(|entry| format!("{}/{}", entry.provider, entry.model))
            .collect()
    }

    #[test]
    fn ac_2_only_installed_and_logged_in_providers_give_models() {
        let catalog = ModelCatalog::builtin();
        let available = catalog.available(&[
            provider("claude", true, true, &[]),
            provider("codex", true, false, &[]),
            provider("cursor", false, true, &[]),
        ]);
        assert_eq!(
            names(&available),
            ["claude/opus", "claude/sonnet", "claude/haiku"]
        );
        assert!(catalog.available(&[]).is_empty());
    }

    #[test]
    fn ac_2_a_provider_that_lists_its_models_narrows_the_catalog() {
        let catalog = ModelCatalog::builtin();
        let available = catalog.available(&[provider("claude", true, true, &["sonnet", "other"])]);
        assert_eq!(names(&available), ["claude/sonnet"]);
    }

    #[test]
    fn the_user_can_adjust_a_model_and_add_another() {
        let catalog = ModelCatalog::builtin().with_overrides(vec![
            entry(
                "claude",
                "haiku",
                ModelTier::Balanced,
                ModelCapabilities::default(),
                &[TaskKind::Docs],
            ),
            entry(
                "claude",
                "custom",
                ModelTier::Top,
                ModelCapabilities::default(),
                &[],
            ),
        ]);
        let haiku = catalog
            .entries()
            .iter()
            .find(|entry| entry.model == "haiku")
            .unwrap();
        assert_eq!(haiku.tier, ModelTier::Balanced);
        assert!(haiku.suits(TaskKind::Docs) && !haiku.suits(TaskKind::Infra));
        assert_eq!(
            catalog.entries().len(),
            ModelCatalog::builtin().entries().len() + 1
        );
    }

    #[test]
    fn an_entry_without_kinds_suits_any_and_tiers_are_ordered() {
        let custom = entry("p", "m", ModelTier::Fast, ModelCapabilities::default(), &[]);
        assert!(TaskKind::ALL.into_iter().all(|kind| custom.suits(kind)));
        assert!(ModelTier::Fast < ModelTier::Balanced && ModelTier::Balanced < ModelTier::Top);
    }

    #[test]
    fn the_builtin_catalog_has_no_repeated_model() {
        let catalog = ModelCatalog::builtin();
        let mut seen = std::collections::HashSet::new();
        for entry in catalog.entries() {
            assert!(seen.insert((&entry.provider, &entry.model)));
        }
    }
}
