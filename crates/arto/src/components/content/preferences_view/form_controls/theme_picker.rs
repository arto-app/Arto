use dioxus::prelude::*;
use rust_i18n::t;

use super::ResetLine;
use crate::config::ColorTheme;

/// A radio group of the colour themes, each card showing the palette it selects.
///
/// The swatch is not a picture of the theme, it is the theme: the card carries
/// `data-theme`, so the same token block that would paint the whole app paints
/// these few boxes instead. A reader can therefore tell dimmed from default,
/// or see what a colour-vision theme does, without applying it first.
///
/// Only the themes matching this slot are shown at first. Picking a light
/// theme for dark mode is allowed — GitHub allows it too — but it is a rare
/// thing to want, and offering every theme at once buries the ones that are
/// actually being chosen between. GitHub's stand apart from the rest, since
/// some of them are there for contrast and colour vision rather than taste.
#[component]
pub fn ThemePicker(
    name: String,
    selected: ColorTheme,
    /// Whether this slot paints dark mode.
    dark_mode: bool,
    on_change: EventHandler<ColorTheme>,
    /// The theme Arto ships in this slot.
    shipped: Option<ColorTheme>,
) -> Element {
    let reset_to = shipped
        .filter(|shipped| shipped != &selected)
        .map(theme_label);

    let (matching, others): (Vec<ColorTheme>, Vec<ColorTheme>) = ColorTheme::ALL
        .into_iter()
        .partition(|theme| theme.is_dark() == dark_mode);

    // A theme already chosen from the other side has to stay visible, so it
    // cannot be folded away again.
    let pinned_open = selected.is_dark() != dark_mode;
    let mut expanded = use_signal(|| pinned_open);
    let showing_others = pinned_open || expanded();

    rsx! {
        div {
            class: "theme-groups",
            ThemeGroups { name: name.clone(), themes: matching, selected, dark: dark_mode, on_change }
            if showing_others {
                ThemeGroups { name, themes: others, selected, dark: !dark_mode, on_change }
            }
        }
        if !pinned_open {
            button {
                r#type: "button",
                class: "theme-cards-toggle",
                onclick: move |_| expanded.toggle(),
                if showing_others {
                    if dark_mode {
                        {t!("preferences.controls.hide_light_themes").to_string()}
                    } else {
                        {t!("preferences.controls.hide_dark_themes").to_string()}
                    }
                } else if dark_mode {
                    {t!("preferences.controls.show_light_themes").to_string()}
                } else {
                    {t!("preferences.controls.show_dark_themes").to_string()}
                }
            }
        }
        ResetLine {
            shipped: reset_to,
            on_reset: move |_| {
                if let Some(shipped) = shipped {
                    on_change.call(shipped);
                }
            },
        }
    }
}

/// The light or the dark themes, GitHub's first and the rest after them.
#[component]
fn ThemeGroups(
    name: String,
    themes: Vec<ColorTheme>,
    selected: ColorTheme,
    /// Whether these are the dark ones, which the headings say.
    dark: bool,
    on_change: EventHandler<ColorTheme>,
) -> Element {
    let (github, editor): (Vec<ColorTheme>, Vec<ColorTheme>) =
        themes.into_iter().partition(|theme| theme.is_github());
    let (github_title, editor_title) = if dark {
        (
            t!("preferences.controls.github_dark_themes").to_string(),
            t!("preferences.controls.editor_dark_themes").to_string(),
        )
    } else {
        (
            t!("preferences.controls.github_light_themes").to_string(),
            t!("preferences.controls.editor_light_themes").to_string(),
        )
    };

    rsx! {
        for (title, themes) in [(github_title, github), (editor_title, editor)] {
            div {
                class: "theme-group",
                role: "group",
                "aria-label": "{title}",
                div { class: "theme-group-title", "{title}" }
                div {
                    class: "option-cards theme-cards",
                    for theme in themes {
                        ThemeCard { name: name.clone(), theme, selected, on_change }
                    }
                }
            }
        }
    }
}

#[component]
fn ThemeCard(
    name: String,
    theme: ColorTheme,
    selected: ColorTheme,
    on_change: EventHandler<ColorTheme>,
) -> Element {
    rsx! {
        label {
            class: "option-card theme-card",
            class: if theme == selected { "selected" },
            input {
                r#type: "radio",
                name: "{name}",
                checked: theme == selected,
                onchange: move |_| on_change.call(theme),
            }
            span {
                class: "theme-preview",
                "data-theme": theme.as_str(),
                span { class: "theme-preview-chrome" }
                span {
                    class: "theme-preview-body",
                    span { class: "theme-preview-line" }
                    span { class: "theme-preview-line theme-preview-line--muted" }
                    // The semantic hues, which is where the themes actually
                    // differ: the colour-vision ones recolour success and
                    // danger, and high contrast deepens every one of them.
                    span {
                        class: "theme-preview-hues",
                        span { class: "theme-preview-hue theme-preview-hue--accent" }
                        span { class: "theme-preview-hue theme-preview-hue--success" }
                        span { class: "theme-preview-hue theme-preview-hue--attention" }
                        span { class: "theme-preview-hue theme-preview-hue--danger" }
                        span { class: "theme-preview-hue theme-preview-hue--done" }
                    }
                }
            }
            span { class: "option-card-title", "{theme_label(theme)}" }
        }
    }
}

/// The theme's name in the interface language. [`ColorTheme::label`] stays
/// English because the CLI and the schema read it too. A theme that is not
/// GitHub's goes by its own name in every language.
fn theme_label(theme: ColorTheme) -> String {
    match theme {
        ColorTheme::Light => t!("preferences.themes.light"),
        ColorTheme::LightHighContrast => t!("preferences.themes.light_high_contrast"),
        ColorTheme::LightColorblind => t!("preferences.themes.light_colorblind"),
        ColorTheme::LightTritanopia => t!("preferences.themes.light_tritanopia"),
        ColorTheme::Dark => t!("preferences.themes.dark"),
        ColorTheme::DarkDimmed => t!("preferences.themes.dark_dimmed"),
        ColorTheme::DarkHighContrast => t!("preferences.themes.dark_high_contrast"),
        ColorTheme::DarkColorblind => t!("preferences.themes.dark_colorblind"),
        ColorTheme::DarkTritanopia => t!("preferences.themes.dark_tritanopia"),
        named => named.label().into(),
    }
    .to_string()
}
