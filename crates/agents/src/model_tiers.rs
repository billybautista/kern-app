//! How capable a model is, roughly: enough to pick a stand-in of a similar
//! level when a model cannot run. The CLIs report their models at run time, so
//! the level comes from fixed words in the model's id or name.

use serde::{Deserialize, Serialize};

use crate::contract::ProviderModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    /// Plans and reviews: the most capable and the most expensive.
    Strong,
    Standard,
    /// Quick and cheap.
    Fast,
}

/// Words that mark a quick, cheap model. Checked before the strong ones, so
/// "pro-mini" is fast.
const FAST_WORDS: &[&str] = &[
    "haiku", "mini", "nano", "flash", "lite", "fast", "small", "spark", "instant",
];
/// Words that mark the most capable model of a family.
const STRONG_WORDS: &[&str] = &["opus", "fable", "pro", "max", "ultra", "high"];

/// The level of a model by its id or name. A model with none of the words is
/// standard.
pub fn tier_of(id: &str, name: &str) -> ModelTier {
    let text = format!("{id} {name}").to_ascii_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let has = |list: &[&str]| words.iter().any(|word| list.contains(word));
    if has(FAST_WORDS) {
        ModelTier::Fast
    } else if has(STRONG_WORDS) {
        ModelTier::Strong
    } else {
        ModelTier::Standard
    }
}

/// The level of `model` in a provider's catalog: `None` is the provider's
/// default model. A model the catalog does not list is judged by its id.
pub fn tier_in(models: &[ProviderModel], model: Option<&str>) -> ModelTier {
    let found = match model {
        Some(id) => models.iter().find(|entry| entry.id == id),
        None => models.iter().find(|entry| entry.is_default),
    };
    match (found, model) {
        (Some(entry), _) => tier_of(&entry.id, &entry.name),
        (None, Some(id)) => tier_of(id, ""),
        (None, None) => ModelTier::Standard,
    }
}

/// The levels to look at for a stand-in of `tier`, closest first: the same
/// one, then the cheaper ones, then the stronger ones.
pub fn closest_tiers(tier: ModelTier) -> [ModelTier; 3] {
    match tier {
        ModelTier::Strong => [ModelTier::Strong, ModelTier::Standard, ModelTier::Fast],
        ModelTier::Standard => [ModelTier::Standard, ModelTier::Fast, ModelTier::Strong],
        ModelTier::Fast => [ModelTier::Fast, ModelTier::Standard, ModelTier::Strong],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, is_default: bool) -> ProviderModel {
        ProviderModel {
            id: id.to_owned(),
            name: id.to_owned(),
            is_default,
            efforts: Vec::new(),
        }
    }

    #[test]
    fn the_level_comes_from_the_words_of_the_model() {
        assert_eq!(tier_of("opus", "Opus"), ModelTier::Strong);
        assert_eq!(tier_of("claude-opus-5-5", ""), ModelTier::Strong);
        assert_eq!(tier_of("gemini-3-pro", ""), ModelTier::Strong);
        assert_eq!(tier_of("sonnet", "Sonnet"), ModelTier::Standard);
        assert_eq!(tier_of("haiku", "Haiku"), ModelTier::Fast);
        assert_eq!(tier_of("gpt-6-mini", ""), ModelTier::Fast);
        assert_eq!(tier_of("gemini-3-pro-flash", ""), ModelTier::Fast);
        // A word inside another one does not count.
        assert_eq!(tier_of("provenance", ""), ModelTier::Standard);
    }

    #[test]
    fn the_default_model_stands_for_no_model() {
        let catalog = [model("opus", true), model("haiku", false)];
        assert_eq!(tier_in(&catalog, None), ModelTier::Strong);
        assert_eq!(tier_in(&catalog, Some("haiku")), ModelTier::Fast);
        assert_eq!(tier_in(&catalog, Some("unlisted-mini")), ModelTier::Fast);
        assert_eq!(tier_in(&[], None), ModelTier::Standard);
    }
}
