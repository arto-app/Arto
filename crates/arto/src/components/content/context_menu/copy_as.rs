use dioxus::prelude::*;
use rust_i18n::t;

use crate::components::context_menu::{ContextMenuItem, ContextMenuSubmenu};
use crate::components::icon::IconName;

/// "Copy As..." submenu: Text / Markdown
#[component]
pub(super) fn CopyAsSubmenu(
    selected_text: String,
    /// The source the page was rendered from.
    source: Option<std::sync::Arc<str>>,
    source_line: Option<u32>,
    source_line_end: Option<u32>,
    on_close: EventHandler<()>,
) -> Element {
    // Show "Markdown" option when the source and at least start line are known.
    let has_markdown_source = source.is_some() && source_line.is_some();

    rsx! {
        ContextMenuSubmenu {
            label: t!("context_menu.copy_as").to_string(),
            icon: Some(IconName::Copy),

            ContextMenuItem {
                label: t!("context_menu.text").to_string(),
                icon: Some(IconName::LetterT),
                on_click: {
                    let text = selected_text.clone();
                    move |_| {
                        crate::utils::clipboard::copy_text(&text);
                        on_close.call(());
                    }
                },
            }

            if has_markdown_source {
                ContextMenuItem {
                    label: "Markdown",
                    icon: Some(IconName::Markdown),
                    on_click: {
                        let source = source.clone().unwrap();
                        let start = source_line.unwrap();
                        let end = source_line_end.unwrap_or(start);
                        let selected_text = selected_text.clone();
                        move |_| {
                            super::copy_markdown_source_direct(
                                source.clone(),
                                start,
                                end,
                                selected_text.clone(),
                            );
                            on_close.call(());
                        }
                    },
                }
            }
        }
    }
}
