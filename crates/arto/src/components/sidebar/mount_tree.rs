//! The mounted sources in the Places face: one group per mount, below the
//! folders, holding the source's tree as its driver lists it.
//!
//! A row is drawn by the file tree's own rules — chevron, icon, label, the
//! same controls — so a source reads as one more place. What differs is
//! that every listing comes from a driver: it arrives a moment later, and
//! can fail, and the row under it says so.

use arto_driver::{Entry, EntryKind};
use arto_types::{Location, RemoteLocation};
use dioxus::prelude::*;
use rust_i18n::t;
use tokio::sync::broadcast::error::RecvError;

use super::context_menu::{open_row_context_menu, SidebarItemKind, SidebarRowRole};
use super::file_explorer::panel_cursor_on;
use crate::components::icon::{Icon, IconName};
use crate::components::sidebar::row_actions::RowActions;
use crate::mounts::{reader_message, Failure, MOUNTS};
use crate::state::sidebar_cursor::opens_under;
use crate::state::{AppState, Group};

/// Every configured mount, each a group of its own.
#[component]
pub fn MountGroups() -> Element {
    let state = use_context::<AppState>();
    // Bumped whenever a driver says something changed, so every listing on
    // screen asks again; a listing still kept is answered without the
    // driver.
    let mut revision = use_signal(|| 0u64);
    use_future(move || async move {
        let mut changes = MOUNTS.subscribe();
        while let Ok(_) | Err(RecvError::Lagged(_)) = changes.recv().await {
            *revision.write() += 1;
        }
    });

    let _ = state.config_revision.read();
    let mounts = crate::mounts::configured();

    rsx! {
        for mount in mounts {
            MountGroup {
                // A changed definition is a new driver: the row starts over,
                // forgetting the top of the source the old one gave.
                key: "{crate::mounts::drawing_key(&mount)}",
                mount: crate::mounts::intern(&mount.id),
                label: mount.label.clone(),
                revision,
            }
        }
    }
}

/// One mount: its label, then the top of its source as its own row.
#[component]
fn MountGroup(mount: &'static str, label: String, revision: ReadSignal<u64>) -> Element {
    let mut state = use_context::<AppState>();
    let group = Group::Mount(mount);
    let row = crate::mounts::mount_row(mount);
    let is_expanded = state.sidebar.read().is_expanded(group, &row, &row);
    // The top of the source, once its driver has started and said what it
    // is. Until then the row is a folder, whose opening starts the driver.
    let mut root = use_signal(|| crate::mounts::root_entry(mount));
    let _ = revision();
    let kind = crate::mounts::root_row_kind(root.read().as_ref());
    let shown = root
        .read()
        .as_ref()
        .map_or_else(|| label.clone(), |root| root.title.clone());
    // What the row reads when the top is a page of its own.
    let document = root
        .read()
        .as_ref()
        .map(|root| Location::Remote(RemoteLocation::new(mount, &root.key)));
    let is_active = document.is_some() && state.current_location() == document;

    let toggle = {
        let row = row.clone();
        move |evt: Event<MouseData>| {
            evt.stop_propagation();
            state.toggle_directory_expansion(group, &row, &row);
        }
    };

    rsx! {
        div {
            class: "left-sidebar-root-group-label",
            span { "{label}" }
        }
        div {
            class: "left-sidebar-tree-node-content left-sidebar-root",
            class: if is_active { "active" },
            class: if panel_cursor_on(&state, group, &row) { "keyboard-focused" },
            oncontextmenu: {
                let (row, document) = (row.clone(), document.clone());
                move |evt: Event<MouseData>| {
                    let item = if kind.is_document() {
                        SidebarItemKind::File
                    } else {
                        SidebarItemKind::Directory
                    };
                    let target = document.clone().unwrap_or_else(|| row.clone());
                    open_row_context_menu(state, &target, item, SidebarRowRole::Entry, &evt);
                }
            },
            onclick: {
                let (row, document) = (row.clone(), document.clone());
                move |_| {
                    if let Some(document) = document.as_ref().filter(|_| kind.is_document()) {
                        state.open_from_panel(document.clone());
                    } else {
                        state.toggle_directory_expansion(group, &row, &row);
                    }
                }
            },
            if kind.is_container() {
                span {
                    class: if is_expanded {
                        "left-sidebar-tree-chevron-wrapper expanded"
                    } else {
                        "left-sidebar-tree-chevron-wrapper"
                    },
                    onclick: toggle,
                    Icon {
                        name: IconName::ChevronRight,
                        size: 16,
                        class: "left-sidebar-tree-chevron",
                    }
                }
            } else {
                span { class: "left-sidebar-tree-spacer" }
            }
            span {
                class: if kind.is_document() { "left-sidebar-tree-file-link" } else { "left-sidebar-tree-dir-link" },
                Icon {
                    name: row_icon(kind, is_expanded),
                    size: 16,
                    class: "left-sidebar-tree-icon",
                }
                span { class: "left-sidebar-tree-label", "{shown}" }
            }
        }
        // Opening the row is what starts the driver; shutting it and opening
        // it again is how a driver that failed is tried again.
        if is_expanded && kind.is_container() {
            MountChildren {
                mount,
                at: None,
                depth: 0,
                above: Vec::new(),
                revision,
                on_root: move |top: Entry| root.set(Some(top)),
            }
        }
    }
}

/// What a listing under a row came to.
/// The key listed, and its entries.
type Listing = Result<(String, Vec<Entry>), Failure>;

/// The entries under `at` — under the top of the source when `None` —
/// asked of the driver when first drawn and whenever it says something
/// changed.
#[component]
fn MountChildren(
    mount: &'static str,
    at: Option<RemoteLocation>,
    depth: usize,
    /// The keys of the rows above this listing, the top of the source first.
    above: Vec<String>,
    revision: ReadSignal<u64>,
    #[props(default)] on_root: Option<EventHandler<Entry>>,
) -> Element {
    let listing = use_resource({
        let at = at.clone();
        move || {
            let at = at.clone();
            let _ = revision();
            async move {
                let at = match at {
                    Some(at) => at,
                    None => {
                        let root = crate::mounts::root(mount.to_string()).await?;
                        if let Some(on_root) = on_root {
                            on_root.call(root.clone());
                        }
                        // A top that is a document alone has nothing under
                        // it to ask for; the row turns into a document.
                        if !root.kind.is_container() {
                            return Ok((root.key, Vec::new()));
                        }
                        RemoteLocation::new(mount, root.key)
                    }
                };
                let entries = crate::mounts::children(at.clone()).await?;
                Ok((at.key, entries))
            }
        }
    });
    let indent_style = format!("--tree-depth: {}", depth + 1);

    let note = |text: String, failed: bool| {
        rsx! {
            div {
                class: "left-sidebar-root-empty left-sidebar-mount-note",
                class: if failed { "failed" },
                style: "{indent_style}",
                "{text}"
            }
        }
    };

    let listed: Option<Listing> = listing.read().clone();
    match &listed {
        None => note(t!("sidebar.explorer.loading").to_string(), false),
        Some(Err(failure)) => note(reader_message(failure), true),
        Some(Ok((_, entries))) if entries.is_empty() => {
            note(t!("sidebar.explorer.empty").to_string(), false)
        }
        Some(Ok((listed, entries))) => {
            let above: Vec<String> = above.iter().cloned().chain([listed.clone()]).collect();
            rsx! {
                for entry in entries.iter().cloned() {
                    MountNode {
                        key: "{entry.key}",
                        mount,
                        entry,
                        depth,
                        above: above.clone(),
                        revision,
                    }
                }
            }
        }
    }
}

/// One entry of a source: a document opens, a folder opens in the tree, and
/// a page with pages under it does both — the row reads it, the chevron
/// opens it.
#[component]
fn MountNode(
    mount: &'static str,
    entry: Entry,
    depth: usize,
    /// The keys of the rows this one is drawn under, the top first.
    above: Vec<String>,
    revision: ReadSignal<u64>,
) -> Element {
    let mut state = use_context::<AppState>();
    let group = Group::Mount(mount);
    let root = crate::mounts::mount_row(mount);
    let at = RemoteLocation::new(mount, &entry.key);
    let row = Location::Remote(at.clone());
    let is_expanded = state.sidebar.read().is_expanded(group, &root, &row);
    let is_active = state.current_location().as_ref() == Some(&row);
    let kind = entry.kind;
    // A row listed under itself — a source whose keys list each other — is
    // drawn, but not opened again, as the keyboard walks it.
    let opens = kind.is_container() && opens_under(&above, &entry.key);
    let indent_style = format!("--tree-depth: {depth}");

    let toggle = {
        let (root, row) = (root.clone(), row.clone());
        move |evt: Event<MouseData>| {
            evt.stop_propagation();
            state.toggle_directory_expansion(group, &root, &row);
        }
    };

    rsx! {
        div {
            class: "left-sidebar-tree-node",
            class: if is_active { "active" },
            class: if panel_cursor_on(&state, group, &row) { "keyboard-focused" },

            div {
                class: "left-sidebar-tree-node-content",
                style: "{indent_style}",
                oncontextmenu: {
                    let row = row.clone();
                    move |evt: Event<MouseData>| {
                        let item = if kind.is_document() {
                            SidebarItemKind::File
                        } else {
                            SidebarItemKind::Directory
                        };
                        open_row_context_menu(state, &row, item, SidebarRowRole::Entry, &evt);
                    }
                },
                onclick: {
                    let (root, row) = (root.clone(), row.clone());
                    move |_| {
                        if kind.is_document() {
                            state.open_from_panel(row.clone());
                        } else if opens {
                            state.toggle_directory_expansion(group, &root, &row);
                        }
                    }
                },

                if opens {
                    span {
                        class: if is_expanded {
                            "left-sidebar-tree-chevron-wrapper expanded"
                        } else {
                            "left-sidebar-tree-chevron-wrapper"
                        },
                        onclick: toggle,
                        Icon {
                            name: IconName::ChevronRight,
                            size: 16,
                            class: "left-sidebar-tree-chevron",
                        }
                    }
                } else {
                    span { class: "left-sidebar-tree-spacer" }
                }

                span {
                    class: if kind.is_document() { "left-sidebar-tree-file-link" } else { "left-sidebar-tree-dir-link" },
                    Icon {
                        name: row_icon(kind, is_expanded),
                        size: 16,
                        class: "left-sidebar-tree-icon",
                    }
                    span { class: "left-sidebar-tree-label", "{entry.title}" }
                }

                RowActions { location: row.clone(), starrable: kind.is_document() }
            }

            if opens && is_expanded {
                MountChildren { mount, at: Some(at), depth: depth + 1, above, revision }
            }
        }
    }
}

fn row_icon(kind: EntryKind, is_expanded: bool) -> IconName {
    match kind {
        EntryKind::Document | EntryKind::Both => IconName::File,
        EntryKind::Container if is_expanded => IconName::FolderOpen,
        EntryKind::Container => IconName::Folder,
    }
}
