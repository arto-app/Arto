use super::super::form_controls::{
    ChoiceItem, OptionCardItem, OptionCards, PreferenceItem, SelectRow, ThemePicker,
};
use crate::components::icon::IconName;
use crate::config::{Config, Language, USER_STYLESHEET_CHANGED_BROADCAST};
use crate::theme::{preview_theme, Theme};
use crate::utils::file_operations;
use dioxus::prelude::*;
use rust_i18n::t;
use std::path::PathBuf;
use tokio::sync::broadcast::error::RecvError;

/// The language of Arto's own words, and which colour themes the
/// window paints.
///
/// What the window does with the theme on the next startup, or in the next
/// window, is asked once for everything in [`super::startup_tab`] rather than
/// again here.
#[component]
pub fn AppearanceTab(config: Signal<Config>) -> Element {
    let language = config.read().language;
    let theme = config.read().theme.clone();
    let defaults = Config::default().theme;

    rsx! {
        div {
            class: "preferences-pane",

            h3 { class: "preference-section-title", {t!("preferences.appearance.language.title").to_string()} }

            LanguageRow {
                selected: language,
                on_change: move |new_language| {
                    config.write().language = new_language;
                },
            }

            h3 { class: "preference-section-title", {t!("preferences.appearance.mode.title").to_string()} }

            PreferenceItem {
                label: t!("preferences.appearance.mode.default_theme.label").to_string(),
                description: t!("preferences.appearance.mode.default_theme.description").to_string(),
                OptionCards {
                    name: "theme-default".to_string(),
                    options: vec![
                        OptionCardItem {
                            value: Theme::Auto,
                            icon: Some(IconName::SunMoon),
                            title: t!("preferences.appearance.mode.default_theme.auto").to_string(),
                            description: None,
                        },
                        OptionCardItem {
                            value: Theme::Light,
                            icon: Some(IconName::Sun),
                            title: t!("preferences.appearance.mode.default_theme.light").to_string(),
                            description: None,
                        },
                        OptionCardItem {
                            value: Theme::Dark,
                            icon: Some(IconName::Moon),
                            title: t!("preferences.appearance.mode.default_theme.dark").to_string(),
                            description: None,
                        },
                    ],
                    selected: theme.default_theme,
                    on_change: move |new_theme| {
                        config.write().theme.default_theme = new_theme;
                    },
                    shipped: Some(defaults.default_theme),
                }
            }

            h3 { class: "preference-section-title", {t!("preferences.appearance.themes.title").to_string()} }

            PreferenceItem {
                label: t!("preferences.appearance.themes.light.label").to_string(),
                description: t!("preferences.appearance.themes.light.description").to_string(),
                ThemePicker {
                    name: "theme-light".to_string(),
                    dark_mode: false,
                    selected: theme.light_theme,
                    on_change: move |new_theme| {
                        config.write().theme.light_theme = new_theme;
                        preview_theme(new_theme);
                    },
                    shipped: Some(defaults.light_theme),
                }
            }

            PreferenceItem {
                label: t!("preferences.appearance.themes.dark.label").to_string(),
                description: t!("preferences.appearance.themes.dark.description").to_string(),
                ThemePicker {
                    name: "theme-dark".to_string(),
                    dark_mode: true,
                    selected: theme.dark_theme,
                    on_change: move |new_theme| {
                        config.write().theme.dark_theme = new_theme;
                        preview_theme(new_theme);
                    },
                    shipped: Some(defaults.dark_theme),
                }
            }

            h3 { class: "preference-section-title", {t!("preferences.appearance.custom_css.title").to_string()} }

            CustomStylesheet { path: Config::custom_css_path() }
        }
    }
}

/// Where the reader's own stylesheet is, whether there is one, and the ways
/// to it.
///
/// Not a setting: the file being there is what turns it on, so nothing here
/// writes `config.json`.
#[component]
fn CustomStylesheet(path: PathBuf) -> Element {
    let location = use_hook(|| CopyValue::new(path.clone()));
    let mut exists = use_signal(|| path.is_file());
    let mut failure = use_signal(|| None::<String>);

    // Made, renamed or removed by another program while the pane is open.
    use_future(move || async move {
        let mut changes = USER_STYLESHEET_CHANGED_BROADCAST.subscribe();
        while let Ok(()) | Err(RecvError::Lagged(_)) = changes.recv().await {
            exists.set(location.read().is_file());
        }
    });

    let edit = move |_| {
        let path = location.read().clone();
        match crate::user_stylesheet::create_if_missing(&path) {
            Ok(()) => {
                failure.set(None);
                // Not `true`: `create_new` also answers "exists" for a directory
                // or a dangling link at the path, which serves nothing.
                exists.set(path.is_file());
                std::thread::spawn(move || crate::user_stylesheet::open(&path));
            }
            Err(error) => {
                tracing::warn!(%error, ?path, "Failed to create the custom stylesheet");
                failure.set(Some(
                    t!(
                        "preferences.appearance.custom_css.create_failed",
                        error = error
                    )
                    .to_string(),
                ));
            }
        }
    };
    let show_in_folder = move |_| {
        let path = location.read().clone();
        if path.is_file() {
            file_operations::reveal_in_finder(&path);
        } else if let Some(directory) = path.parent() {
            file_operations::open_directory_in_finder(directory);
        }
    };

    rsx! {
        PreferenceItem {
            label: "custom.css".to_string(),
            description: t!("preferences.appearance.custom_css.description").to_string(),
            div {
                class: "about-config-dir-row",
                input {
                    class: "about-config-dir-input",
                    r#type: "text",
                    "aria-label": "custom.css",
                    value: "{path.display()}",
                    readonly: true,
                }
                button {
                    class: "about-config-dir-button",
                    onclick: edit,
                    {t!("preferences.appearance.custom_css.edit").to_string()}
                }
                button {
                    class: "about-config-dir-button",
                    onclick: show_in_folder,
                    {t!("preferences.appearance.custom_css.show_in_folder").to_string()}
                }
            }
            p {
                class: "preference-description spacing-top-sm",
                role: "status",
                if exists() {
                    {t!("preferences.appearance.custom_css.status_active").to_string()}
                } else {
                    {t!("preferences.appearance.custom_css.status_missing").to_string()}
                }
            }
            p {
                class: "preference-warning",
                {t!("preferences.appearance.custom_css.remote_warning").to_string()}
            }
            if let Some(failure) = failure() {
                p { class: "preference-warning", role: "alert", "{failure}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus_ssr::render_element;

    fn shown_for(path: PathBuf) -> String {
        render_element(rsx! {
            CustomStylesheet { path }
        })
    }

    #[test]
    fn a_stylesheet_that_is_not_there_is_said_to_be_not_created_yet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.css");

        let html = shown_for(path);

        assert!(html.contains("Not created yet"), "{html}");
        assert!(!html.contains("In use"), "{html}");
    }

    #[test]
    fn a_stylesheet_that_is_there_is_said_to_be_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.css");
        std::fs::write(&path, "").unwrap();

        let html = shown_for(path);

        assert!(html.contains("In use"), "{html}");
    }

    #[test]
    fn the_reader_is_told_that_remote_addresses_are_connected_to() {
        let dir = tempfile::tempdir().unwrap();

        let html = shown_for(dir.path().join("custom.css"));

        assert!(html.contains("Arto connect to that server"), "{html}");
    }
}

/// The interface language, as a list that grows with the languages Arto has.
///
/// The language this launch shows cannot change under the running app (see
/// `crate::i18n`), so a choice that would show another one offers the restart
/// that brings it about rather than leaving the reader to find it.
#[component]
fn LanguageRow(selected: Language, on_change: EventHandler<Language>) -> Element {
    let label = |language: Language| match crate::i18n::native_name(language) {
        Some(name) => name.to_string(),
        None => t!("preferences.appearance.language.auto").to_string(),
    };
    let options = crate::i18n::CHOICES
        .iter()
        .map(|&language| ChoiceItem {
            value: language,
            label: label(language),
        })
        .collect::<Vec<_>>();
    let needs_restart = crate::i18n::locale_at_launch(selected) != crate::i18n::locale();

    rsx! {
        SelectRow {
            label: t!("preferences.appearance.language.label").to_string(),
            description: t!("preferences.appearance.language.description").to_string(),
            options,
            selected,
            on_change,
            shipped: Config::default().language,
            if needs_restart {
                div {
                    class: "preference-restart",
                    span { {t!("preferences.appearance.language.restart_note").to_string()} }
                    button {
                        class: "use-current-button",
                        onclick: move |_| crate::relaunch::request(),
                        {t!("preferences.appearance.language.restart").to_string()}
                    }
                }
            }
        }
    }
}
