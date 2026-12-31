use crate::components::icon::{Icon, IconName};
use crate::config::Config;
use crate::utils::file_operations;
use dioxus::prelude::*;
use rust_i18n::t;

#[component]
pub fn AboutTab() -> Element {
    let icon = crate::assets::app_icon_data_url();
    let version_text = t!(
        "preferences.about.version",
        version = env!("ARTO_BUILD_VERSION")
    )
    .to_string();
    let config_dir_path = Config::path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let config_dir_text = config_dir_path.display().to_string();

    rsx! {
        div {
            class: "about-page",

            div {
                class: "about-container",

                // Icon
                div {
                    class: "about-icon",
                    img {
                        src: "{icon}",
                        alt: "Arto",
                    }
                }

                // Title
                h2 { class: "about-title", "Arto" }

                // Version
                p { class: "about-version", "{version_text}" }

                // Tagline
                p { class: "about-tagline", "The Art of Reading Markdown." }

                // Description
                p { class: "about-description",
                    {t!("preferences.about.description").to_string()}
                }

                // Configuration directory
                div {
                    class: "about-config-dir",
                    p { class: "about-config-dir-label", {t!("preferences.about.config_dir").to_string()} }
                    div {
                        class: "about-config-dir-row",
                        input {
                            class: "about-config-dir-input",
                            r#type: "text",
                            value: "{config_dir_text}",
                            readonly: true,
                        }
                        button {
                            class: "about-config-dir-button",
                            onclick: {
                                let config_dir_path = config_dir_path.clone();
                                move |_| {
                                    file_operations::open_directory_in_finder(&config_dir_path);
                                }
                            },
                            span { class: "about-link-icon", Icon { name: IconName::FolderOpen, size: 18 } }
                            span { class: "about-link-text", {t!("preferences.about.open_in_finder").to_string()} }
                        }
                    }
                }

                // Links (card style like no-file-hints)
                div {
                    class: "about-links",
                    a {
                        href: "https://github.com/arto-app/Arto",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        class: "about-link",
                        span { class: "about-link-icon", Icon { name: IconName::BrandGithub, size: 20 } }
                        span { class: "about-link-text", {t!("preferences.about.view_on_github").to_string()} }
                    }
                    a {
                        href: "https://github.com/arto-app/Arto/issues",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        class: "about-link",
                        span { class: "about-link-icon", Icon { name: IconName::Bug, size: 20 } }
                        span { class: "about-link-text", {t!("preferences.about.report_issue").to_string()} }
                    }
                }

                ThemeLicenses {}

                // Footer
                div {
                    class: "about-footer",
                    p { {t!("preferences.about.created_by", author = "lambdalisue").to_string()} }
                    p { "Copyright © 2025 lambdalisue" }
                }
            }
        }
    }
}

#[component]
fn ThemeLicenses() -> Element {
    let document = use_memo(|| {
        arto_markdown::render_to_html(
            arto_page::theme_licenses(),
            "theme-licenses.md",
            &arto_markdown::RenderOptions::default(),
        )
        .expect("the bundled theme licences render")
        .html
    });
    rsx! {
        details {
            class: "about-licenses",
            summary { {t!("preferences.about.theme_licenses").to_string()} }
            div { class: "markdown-body", dangerous_inner_html: "{document}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_shows_the_licence_of_every_editor_theme() {
        let mut dom = VirtualDom::new(ThemeLicenses);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);

        let document = arto_page::theme_licenses();
        let notices: Vec<_> = document
            .lines()
            .filter(|line| line.starts_with("Copyright (c)"))
            .collect();
        assert!(!notices.is_empty());
        for notice in notices {
            let notice = html_escape::encode_text(notice);
            assert!(html.contains(&*notice), "{notice} is not shown");
        }
        for theme in crate::config::ColorTheme::ALL
            .iter()
            .filter(|theme| !theme.is_github())
        {
            assert!(html.contains(theme.as_str()), "{}", theme.as_str());
        }
    }
}
