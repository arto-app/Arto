//! The Links face of the sidebar panel: the documents that link to the one
//! on screen.
//!
//! A face rather than a section of the document or a list in the gutter,
//! because it answers a question asked while reading — "what else talks
//! about this?" — and the panel is where a list sits beside the document
//! without taking its place. The search itself is [`crate::backlinks`]'s;
//! this is only what it found, drawn as the panel draws every other list.

use arto_types::Location;
use dioxus::prelude::*;
use rust_i18n::t;

use crate::backlinks::{ResolvedLink, Source, BACKLINKS_CHANGED};
use crate::components::document_name::DocumentName;
use crate::components::icon::{Icon, IconName};
use crate::components::sidebar::context_menu::{
    open_row_context_menu, SidebarItemKind, SidebarRowRole,
};
use crate::components::sidebar::row_actions::RowActions;
use crate::files::FILES_CHANGED;
use crate::state::{AppState, FocusedPanel};
use tokio::sync::broadcast::error::RecvError;

/// Ask for the document on screen to be searched for, if it has not been
/// lately.
fn ensure(state: &AppState) {
    if let Some((root, target)) = state.backlinks_scope() {
        let options = crate::config::CONFIG.read().markdown.clone();
        crate::backlinks::ensure(&root, &target, &options);
    }
}

/// Why the face has no list to show.
#[derive(Debug, PartialEq)]
enum Empty {
    OpenDocument,
    /// The document's source does not offer backlinks, so no folder opened
    /// would bring any.
    NotLookedFor,
    OpenFolder,
    Scanning,
    NoneFound,
}

/// What stands in for the list: from whether a document is open and its
/// source looks for links (`backlinks`), whether there is a folder to look
/// in (`scoped`), and whether the search has answered and found any.
fn empty(backlinks: Option<bool>, scoped: bool, found_any: Option<bool>) -> Option<Empty> {
    match (backlinks, scoped, found_any) {
        (None, _, _) => Some(Empty::OpenDocument),
        (Some(false), _, _) => Some(Empty::NotLookedFor),
        (Some(true), false, _) => Some(Empty::OpenFolder),
        (Some(true), true, None) => Some(Empty::Scanning),
        (Some(true), true, Some(false)) => Some(Empty::NoneFound),
        (Some(true), true, Some(true)) => None,
    }
}

#[component]
pub fn LinksFace() -> Element {
    let state = use_context::<AppState>();
    let mut revision = use_signal(|| 0u32);

    // Read inside the effect, so a new document on screen is a new search.
    use_effect(move || ensure(&state));

    use_future(move || async move {
        let mut listed = FILES_CHANGED.subscribe();
        let mut searched = BACKLINKS_CHANGED.subscribe();
        loop {
            let result = tokio::select! {
                result = listed.recv() => result,
                result = searched.recv() => result,
            };
            if matches!(result, Err(RecvError::Closed)) {
                break;
            }
            // A listing that has just arrived is what a search was waiting
            // for, and a search that finished may have been thrown away by a
            // reload; asking again covers both, and is nothing when the
            // search on hand is fresh.
            ensure(&state);
            *revision.write() += 1;
        }
    });

    // Read so a finished search redraws the list; the number says nothing.
    let _ = revision();
    let scope = state.backlinks_scope();
    let found = scope
        .as_ref()
        .and_then(|(root, target)| crate::backlinks::lookup(root, target));
    let cursor = if *state.focused_panel.read() == FocusedPanel::Panel {
        state.panel_cursor.read().clone()
    } else {
        None
    };
    let empty = empty(
        state
            .current_location()
            .map(|current| crate::sources::capabilities(&current).backlinks),
        scope.is_some(),
        found.as_ref().map(|found| !found.sources.is_empty()),
    )
    .map(|empty| match empty {
        Empty::OpenDocument => t!("sidebar.links.open_document").to_string(),
        Empty::NotLookedFor => t!("sidebar.links.not_looked_for").to_string(),
        Empty::OpenFolder => t!("sidebar.links.open_folder").to_string(),
        Empty::Scanning => t!("sidebar.links.scanning").to_string(),
        Empty::NoneFound => t!("sidebar.links.none").to_string(),
    });

    rsx! {
        div {
            class: "left-sidebar-face",

            div {
                class: "left-sidebar-face-list",

                div {
                    class: "left-sidebar-root-group-label",
                    span { {t!("sidebar.links.heading").to_string()} }
                }

                if let Some(message) = empty {
                    div { class: "left-sidebar-explorer-empty", "{message}" }
                }

                if let Some(found) = found.as_ref() {
                    for source in found.sources.iter() {
                        SourceRow {
                            key: "{source.path.display()}",
                            source: source.clone(),
                            is_keyboard_focused: cursor
                                .as_ref()
                                .is_some_and(|(_, at)| *at == Location::from(&source.path)),
                        }
                    }
                    if found.partial {
                        div {
                            class: "left-sidebar-explorer-empty",
                            {t!("sidebar.links.partial").to_string()}
                        }
                    }
                }
            }
        }
    }
}

/// One document that links here, and under it each line that does.
#[component]
fn SourceRow(source: Source, is_keyboard_focused: bool) -> Element {
    let mut state = use_context::<AppState>();
    let location = Location::from(&source.path);
    let first_line = source.first_line();

    rsx! {
        div {
            class: "left-sidebar-tree-node-content left-sidebar-links-row",
            class: if is_keyboard_focused { "keyboard-focused" },
            onclick: {
                let location = location.clone();
                move |_| match first_line {
                    Some(line) => state.open_from_panel_at(location.clone(), line),
                    None => state.open_from_panel(location.clone()),
                }
            },
            oncontextmenu: {
                let location = location.clone();
                move |evt: Event<MouseData>| {
                    open_row_context_menu(
                        state,
                        &location,
                        SidebarItemKind::File,
                        SidebarRowRole::Entry,
                        &evt,
                    );
                }
            },
            Icon { name: IconName::File, size: 16, class: "left-sidebar-tree-icon" }
            span {
                class: "left-sidebar-tree-label",
                DocumentName { location: location.clone() }
            }
            RowActions { location: location.clone() }
        }
        for link in source.links.iter() {
            LinkExcerpt {
                key: "{link.line}",
                location: location.clone(),
                link: link.clone(),
            }
        }
    }
}

/// The line a link was written on, with the link picked out; opens the
/// source there.
#[component]
fn LinkExcerpt(location: Location, link: ResolvedLink) -> Element {
    let mut state = use_context::<AppState>();
    let (before, marked, after) = link.excerpt.parts();
    let line = link.line;

    rsx! {
        div {
            class: "left-sidebar-links-excerpt",
            title: t!("sidebar.links.line", line = line).to_string(),
            onclick: move |_| state.open_from_panel_at(location.clone(), line),
            "{before}"
            mark { "{marked}" }
            "{after}"
        }
    }
}
