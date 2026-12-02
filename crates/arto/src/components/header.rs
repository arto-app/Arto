mod breadcrumb_menu;

use dioxus::prelude::*;
use rust_i18n::t;

use crate::components::app_menu::AppMenu;
use crate::components::bookmark_button::BookmarkButton;
use crate::components::find::HeaderFind;
use crate::components::header::breadcrumb_menu::Breadcrumb;
use crate::components::icon::{Icon, IconName};
use crate::components::lens_controls::LensControls;
use crate::components::reading_time::ReadingTime;
use crate::components::theme_selector::ThemeSelector;
use crate::state::AppState;
use arto_types::Location;

#[component]
pub fn Header() -> Element {
    let mut state = use_context::<AppState>();

    let mut is_menu_open = use_signal(|| false);

    let document = state.document();
    let location = document.location().cloned();
    let file = document.display_name();
    // A search takes the breadcrumb's room rather than a row of its own: one
    // row is all it needs once the pinned marks live in the contents, and a
    // row of its own is a row over the top of the document.
    let finding = *state.search_open.read();
    // Both of the right-hand controls act on a document: one searches it, the
    // other decides how wide it is set. With no document they can do neither,
    // and a control that cannot act is not drawn.
    let reading = !document.is_empty();

    let is_reloading = use_signal(|| false);
    let mut is_reloading_write = is_reloading;

    let on_reload = move |_| {
        // Set reloading state
        is_reloading_write.set(true);

        state.reload_document_afresh();

        // Reset reloading state after animation
        spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(600)).await;
            is_reloading_write.set(false);
        });
    };

    // Copy feedback state
    let mut is_copied = use_signal(|| false);

    rsx! {
        div {
            class: "header",

            // File name display (left side) with navigation buttons
            div {
                class: "header-left",

                // Everything the app can do, in the window it applies to.
                // macOS has a menu bar of its own, but it belongs to whichever
                // window is frontmost and sits at the top of the screen rather
                // than at the top of the window, so this one is drawn there
                // too.
                button {
                    class: "nav-button app-menu-button",
                    class: if *is_menu_open.read() { "active" },
                    // No `title`: the menu opens directly under this glyph,
                    // and the tooltip would land on its first item. Taking the
                    // attribute away once the menu is open is too late —
                    // WebKit reads it when the pointer arrives and shows it a
                    // moment later, and by then the pointer has not moved, so
                    // the text it already read is what appears. A control that
                    // opens a panel under itself gets no tooltip at all; the
                    // panel says what the tooltip would.
                    "aria-label": t!("header.menu").to_string(),
                    onclick: move |_| is_menu_open.toggle(),
                    Icon { name: IconName::Menu2 }
                }

                if finding {
                    HeaderFind {}
                }

                // The name of what is being read is also the way back to
                // what was read before it.
                if !finding {
                    Breadcrumb { label: file }
                }

                div {
                    class: "file-action-buttons",
                    hidden: finding,

                    // Bookmark, copy path, and reload buttons (shown on hover)
                    if let Some(location) = location {
                        // Bookmark button
                        BookmarkButton { location: location.clone() }

                        // A file's path, or the link to a mounted document
                        // where its source shows it — which not every
                        // source has.
                        if let Some((copied, title)) = match &location {
                            Location::Local(path) => Some((
                                path.to_string_lossy().to_string(),
                                t!("header.copy_full_path").to_string(),
                            )),
                            Location::Remote(_) => crate::mounts::url(&location)
                                .map(|url| (url, t!("header.copy_source_url").to_string())),
                        } {
                        button {
                            class: "nav-button copy-button",
                            class: if *is_copied.read() { "copied" },
                            title,
                            onclick: {
                                let path_str = copied;
                                move |_| {
                                    crate::utils::clipboard::copy_text(&path_str);
                                    // Show success feedback
                                    is_copied.set(true);
                                    spawn(async move {
                                        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                                        is_copied.set(false);
                                    });
                                }
                            },
                            Icon {
                                name: if *is_copied.read() { IconName::Check } else { IconName::Copy },
                            }
                        }
                        }

                        // Reload button (next to copy button)
                        button {
                            class: "nav-button reload-button",
                            class: if *is_reloading.read() { "reloading" },
                            onclick: on_reload,
                            title: t!("header.reload_file").to_string(),
                            Icon { name: IconName::Refresh }
                        }
                    }
                }
            }

            // Right side controls
            div {
                class: "header-right",

                if reading {
                ReadingTime {}

                LensControls {}

                // Search button
                button {
                    class: "nav-button search-button",
                    class: if *state.search_open.read() { "active" },
                    title: t!("header.search_in_page").to_string(),
                    // The field focuses itself as it mounts.
                    onclick: move |_| state.toggle_search(),
                    Icon { name: IconName::Search }
                }

                // Full-width content toggle
                button {
                    class: "nav-button full-width-button",
                    class: if *state.content_full_width.read() { "active" },
                    title: if *state.content_full_width.read() { t!("header.full_width.disable").to_string() } else { t!("header.full_width.enable").to_string() },
                    onclick: move |_| state.toggle_content_full_width(),
                    Icon {
                        name: if *state.content_full_width.read() { IconName::ViewportNarrow } else { IconName::ViewportWide },
                    }
                }

                // Focus mode. The header folds away while focusing, so this
                // is the way in; the way out is the key, Escape, or a click
                // on the page.
                button {
                    class: "nav-button focus-mode-button",
                    class: if *state.focus_mode.read() { "active" },
                    title: t!("header.focus_mode").to_string(),
                    onclick: move |_| state.toggle_focus_mode(),
                    Icon { name: IconName::Focus2 }
                }
                }

                // Theme selector
                ThemeSelector { current_theme: state.current_theme }
            }

            if *is_menu_open.read() {
                AppMenu {
                    on_close: move |_| is_menu_open.set(false),
                }
            }

        }
    }
}
