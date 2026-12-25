use super::edit;
use crate::config::{
    Config, Translation, TranslationDirection, TranslationLanguage, TranslationSource,
    TranslationSwitch,
};
use dioxus::prelude::*;
use rust_i18n::t;

#[component]
pub(super) fn TranslationFields(
    config: Signal<Config>,
    index: usize,
    translation: Translation,
) -> Element {
    let direction = match translation.direction {
        TranslationDirection::Switch(_) => "ja-en",
        TranslationDirection::Fixed {
            to: TranslationLanguage::Ja,
            ..
        } => "ja",
        TranslationDirection::Fixed {
            to: TranslationLanguage::En,
            ..
        } => "en",
    };
    rsx! {
        p { class: "preference-description", {t!("translation.local_description").to_string()} }
        label {
            class: "lens-field",
            span { class: "lens-field-label", {t!("translation.direction").to_string()} }
            select {
                class: "lens-input",
                value: direction,
                onchange: move |event| {
                    let direction = match event.value().as_str() {
                        "ja-en" => TranslationDirection::Switch(TranslationSwitch::JapaneseEnglish),
                        "en" => TranslationDirection::Fixed { from: TranslationSource::Auto, to: TranslationLanguage::En },
                        _ => TranslationDirection::Fixed { from: TranslationSource::Auto, to: TranslationLanguage::Ja },
                    };
                    edit(config, index, |lens| { if let Some(translation) = &mut lens.translation { translation.direction = direction; } });
                },
                option { value: "ja", {t!("translation.to_japanese").to_string()} }
                option { value: "en", {t!("translation.to_english").to_string()} }
                option { value: "ja-en", "日本語 ⇄ English" }
            }
        }

    }
}
