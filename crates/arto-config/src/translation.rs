//! Settings for translation models managed by Arto.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A translation model whose weights and runtime Arto manages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TranslationModel {
    #[default]
    #[serde(rename = "plamo-3-translate-0.8b")]
    Plamo,
}

/// The supported translation languages, named by their language code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TranslationLanguage {
    En,
    #[default]
    Ja,
}

/// Where a translation goes. `auto` lets the model detect the input language.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TranslationSource {
    #[default]
    Auto,
    En,
    Ja,
}

/// A fixed destination, or Japanese-English translation in either direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TranslationDirection {
    Fixed {
        from: TranslationSource,
        to: TranslationLanguage,
    },
    Switch(TranslationSwitch),
}

/// The automatic language pair supported by PLaMo's translation prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TranslationSwitch {
    #[serde(rename = "ja-en")]
    JapaneseEnglish,
}

/// A built-in translation, independent of how its answer is displayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Translation {
    #[serde(default)]
    /// Read compatibility for translation-only preview configurations.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub model: TranslationModel,
    pub direction: TranslationDirection,
}

impl Default for Translation {
    fn default() -> Self {
        Self {
            model: TranslationModel::Plamo,
            direction: TranslationDirection::Fixed {
                from: TranslationSource::Auto,
                to: TranslationLanguage::Ja,
            },
        }
    }
}

impl TranslationModel {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Plamo => "plamo-3-translate-0.8b",
        }
    }
}
