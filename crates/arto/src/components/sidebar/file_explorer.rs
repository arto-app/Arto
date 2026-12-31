use dioxus::prelude::*;
use rust_i18n::t;

use arto_types::Location;

use super::context_menu::{open_tree_row_context_menu, SidebarItemKind, SidebarRowRole};
use crate::components::icon::{Icon, IconName};
use crate::components::reorder::{drop_class, drop_side, DragRow};
use crate::components::sidebar::row_actions::RowActions;
use crate::sources::{Item, Listing};
use crate::state::sidebar_cursor::shown_in_tree;
use crate::state::{AppState, FocusedPanel, Group};
use crate::watcher::use_watch;

#[component]
pub fn FileExplorer() -> Element {
    let mut state = use_context::<AppState>();
    // Memos rather than plain reads: each root's watcher must restart only when
    // the set of roots changes, not on every other sidebar field update.
    let places = use_memo(move || state.sidebar.read().roots_of(Group::Bookmark));
    let temps = use_memo(move || state.sidebar.read().roots_of(Group::Current));
    // Refresh counter to force DirectoryTree re-render. Sourced from AppState
    // (not a local signal) so the hoisted context menu's "Reload" action can
    // trigger a refresh from outside this subtree.
    let refresh_counter = state.sidebar_refresh_counter;

    // Bookmarking a folder is what makes it a place, so the two lists are one
    // list seen twice; this is where the tree picks the change up.
    use_future(move || async move {
        let mut rx = crate::bookmarks::BOOKMARKS.subscribe();
        while rx.recv().await.is_ok() {
            state.sync_places();
        }
    });

    // A source is in the panel while it is configured and its extension is
    // installed, so a change to either redraws the sources here, in every
    // window.
    let mut extensions_revision = use_signal(|| 0u32);
    use_future(move || async move {
        let mut rx = crate::extensions::changes();
        while rx.recv().await.is_ok() {
            *extensions_revision.write() += 1;
        }
    });
    let sources = use_memo(move || {
        let _ = state.config_revision.read();
        let _ = extensions_revision.read();
        crate::sources::extra_roots()
    });

    rsx! {
        div {
            class: "left-sidebar-explorer",
            key: "{refresh_counter}",

            // Where this window is, which is one folder, and the first thing
            // the tree has to answer. Always drawn, even when it is nowhere
            // yet: the glyph beside the label is the only way to say where,
            // and a control that appears once the answer exists cannot be the
            // thing that answers.
            RootGroup {
                label: t!("sidebar.explorer.current").to_string(),
                roots: temps(),
                group: Group::Current,
                refresh_counter,
                on_change: move |_| {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        state.add_root(dir);
                    }
                },
            }

            if !places().is_empty() {
                RootGroup {
                    label: t!("sidebar.explorer.bookmarks").to_string(),
                    roots: places(),
                    group: Group::Bookmark,
                    refresh_counter,
                    reorderable: true,
                }
            }

            // What sources put in the panel of their own accord, each a
            // group of its own under the name it was given.
            for root in sources() {
                RootGroup {
                    key: "{root.id}",
                    label: root.label.clone(),
                    roots: vec![root.location.clone()],
                    group: Group::Source(root.id),
                    refresh_counter,
                }
            }

            // A folder chosen through a dialog is a deliberate act, so it
            // becomes a place — bookmarking it and rooting the tree at it are
            // the same thing.
            div {
                class: "left-sidebar-add-root",
                onclick: move |_| {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        crate::bookmarks::toggle_bookmark(dir);
                    }
                },
                Icon { name: IconName::FolderPlus, size: 12 }
                span { {t!("sidebar.explorer.add_folder").to_string()} }
            }
        }
    }
}

/// Whether the panel's keyboard cursor is resting on this row.
///
/// Both halves matter: a cursor left behind in a face nobody is looking at
/// would mark a row the keyboard cannot move.
fn panel_cursor_on(state: &AppState, group: Group, row: &Location) -> bool {
    *state.focused_panel.read() == FocusedPanel::Panel
        && state
            .panel_cursor
            .read()
            .as_ref()
            .is_some_and(|(at_group, at)| *at_group == group && at == row)
}

/// One labelled group of roots — the places, or this window's temporaries.
///
/// The label is a hairline with a word on it, the same device the history uses
/// for its date groups: two groups of the same surface meeting is the one place
/// left where a line is the only thing that can separate them.
#[component]
fn RootGroup(
    label: String,
    roots: Vec<Location>,
    /// Which of the tree's groups these roots are drawn in.
    group: Group,
    refresh_counter: Signal<u32>,
    /// Offered on the group whose root the window can be moved to another
    /// folder — which is the window's own, never the places.
    on_change: Option<EventHandler<()>>,
    /// Whether the rows of this group are a list somebody arranged. The places
    /// are; the one folder this window is in has no order to be in.
    #[props(default = false)]
    reorderable: bool,
) -> Element {
    let mut dragging = use_signal(|| None::<DragRow<Location>>);
    let mut drop_target = use_signal(|| None::<DragRow<Location>>);

    rsx! {
        div {
            class: "left-sidebar-root-group-label",
            span { "{label}" }
            if let Some(on_change) = on_change {
                button {
                    class: "left-sidebar-root-group-action",
                    title: t!("sidebar.explorer.change_folder").to_string(),
                    onclick: move |_| on_change.call(()),
                    Icon { name: IconName::FolderOpen, size: 12 }
                }
            }
        }
        if roots.is_empty() {
            div { class: "left-sidebar-root-empty", {t!("sidebar.explorer.no_folder").to_string()} }
        }

        for (index, root) in roots.into_iter().enumerate() {
            RootSubtree {
                key: "{root}",
                root: root.clone(),
                group,
                refresh_counter,
                index,
                reorderable,
                is_dragging: dragging.read().as_ref().map(|(at, _)| *at) == Some(index),
                drop_side: drop_side(&dragging.read(), &drop_target.read(), index),
                on_drag_start: move |row| dragging.set(Some(row)),
                on_drag_over: move |row| {
                    if dragging.read().is_some() {
                        drop_target.set(Some(row));
                    }
                },
                on_drag_leave: move |_| drop_target.set(None),
                on_drag_end: move |_| {
                    if let (Some((from, moved)), Some((to, target))) =
                        (dragging.take(), drop_target.take())
                    {
                        crate::bookmarks::move_bookmark(&moved, &target, from < to);
                    }
                },
            }
        }
    }
}

/// A root and everything shown under it.
#[component]
fn RootSubtree(
    root: Location,
    /// Which of the tree's groups this row is drawn in.
    group: Group,
    refresh_counter: Signal<u32>,
    /// Where this root is drawn in its group, which is what a drag reads to
    /// tell which way it is going.
    index: usize,
    /// Whether this group is a list somebody arranged. Only the places are.
    reorderable: bool,
    is_dragging: bool,
    /// Which side of this row a dragged one would land on, when it is the row
    /// being rested on.
    drop_side: Option<bool>,
    on_drag_start: EventHandler<DragRow<Location>>,
    on_drag_over: EventHandler<DragRow<Location>>,
    on_drag_leave: EventHandler<()>,
    on_drag_end: EventHandler<()>,
) -> Element {
    let mut state = use_context::<AppState>();
    let watched = use_memo({
        let root = root.clone();
        move || root.clone()
    });
    use_directory_watcher(watched.into(), refresh_counter);

    let name = crate::sources::name(&root).unwrap_or_else(|| root.to_string());
    let row = root.clone();
    let is_expanded = state.sidebar.read().is_expanded(group, &row, &row);
    // A root is what its source says it is, like any other row: a folder,
    // a document, or a page with pages under it. Until the source has said,
    // it is a folder, whose opening asks.
    let kind = crate::sources::kind(&root).unwrap_or(crate::sources::ItemKind::Container);
    let (reads, opens) = (kind.is_document(), kind.is_container());

    rsx! {
        // A root is a row of the tree it heads, drawn by the tree's own rules:
        // the same chevron in the same place, the same icon, the same size. It
        // differs only in where it starts, which is what makes it a root.
        div {
            class: "left-sidebar-tree-node-content left-sidebar-root",
            class: if panel_cursor_on(&state, group, &row) { "keyboard-focused" },
            class: if is_dragging { "dragging" },
            class: "{drop_class(drop_side)}",
            draggable: reorderable,
            ondragstart: {
                let root = root.clone();
                move |evt: Event<DragData>| {
                    evt.stop_propagation();
                    on_drag_start.call((index, root.clone()));
                }
            },
            // A group that cannot be rearranged accepts nothing: taking the
            // default here would make every root row swallow the files dropped
            // on it, which the window as a whole is listening for.
            ondragover: {
                let root = root.clone();
                move |evt: Event<DragData>| {
                    if !reorderable {
                        return;
                    }
                    evt.stop_propagation();
                    evt.prevent_default();
                    on_drag_over.call((index, root.clone()));
                }
            },
            ondragleave: move |evt: Event<DragData>| {
                evt.stop_propagation();
                on_drag_leave.call(());
            },
            ondragend: move |evt: Event<DragData>| {
                evt.stop_propagation();
                on_drag_end.call(());
            },
            // Closing a root is rare and irreversible-looking, so it lives
            // where the other rare things live rather than as a cross drawn on
            // every root for the life of the window.
            oncontextmenu: {
                let row = row.clone();
                move |evt: Event<MouseData>| {
                    let role = if group == Group::Bookmark {
                        SidebarRowRole::PlaceRoot
                    } else {
                        SidebarRowRole::CurrentRoot
                    };
                    let kind = if reads {
                        SidebarItemKind::File
                    } else {
                        SidebarItemKind::Directory
                    };
                    open_tree_row_context_menu(state, (group, &row), &row, kind, role, &evt);
                }
            },
            onclick: {
                let row = row.clone();
                move |_| {
                    if reads {
                        state.open_from_panel(row.clone());
                    } else {
                        state.toggle_directory_expansion(group, &row, &row);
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
                    onclick: {
                        let row = row.clone();
                        move |evt: Event<MouseData>| {
                            evt.stop_propagation();
                            state.toggle_directory_expansion(group, &row, &row);
                        }
                    },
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
                class: if reads { "left-sidebar-tree-file-link" } else { "left-sidebar-tree-dir-link" },
                Icon {
                    name: match (reads, is_expanded) {
                        (true, _) => IconName::File,
                        (false, true) => IconName::FolderOpen,
                        (false, false) => IconName::Folder,
                    },
                    size: 16,
                    class: "left-sidebar-tree-icon",
                }
                span { class: "left-sidebar-tree-label", "{name}" }
            }

            // When something under it was last read, in the column every
            // other list keeps for it. Not on the window's own folder: that
            // one is answering "where am I", and it is being read in now.
            if group == Group::Bookmark {
                if let Some(at) = crate::visits::last_read_under(&root) {
                    span {
                        class: "left-sidebar-row-when",
                        "{crate::visits::short_when(at, chrono::Local::now())}"
                    }
                }
            }

            // A root is a folder like the ones under it, so it answers to the
            // same controls. The window's own folder is already the folder the
            // window is in, so there is nowhere for it to be moved to, and it
            // is not on a list to be taken off.
            RowActions {
                location: row.clone(),
                rootable: group == Group::Bookmark,
                root: true,
                place: group == Group::Bookmark,
                starred: group == Group::Bookmark,
            }
        }

        if opens && is_expanded {
            DirectoryTree { group, root: row.clone(), at: row.clone(), refresh_counter }
        }
    }
}

#[component]
fn DirectoryTree(
    group: Group,
    /// The root this subtree descends from, which with the group is what
    /// identifies each of its rows.
    root: Location,
    at: Location,
    refresh_counter: Signal<u32>,
) -> Element {
    let listing = crate::sources::listing(&at);

    rsx! {
        div {
            class: "left-sidebar-tree",
            key: "{refresh_counter}",
            ListingRows { group, root, listing, depth: 0, refresh_counter }
        }
    }
}

/// Renders the children of an expanded directory.
///
/// Separated from `FileTreeNode` so that Dioxus component memoization prevents
/// re-asking the source when only unrelated state (the document, sidebar
/// toggles)
/// changes — `DirectoryChildren` only re-renders when `at` or
/// `refresh_counter` actually change.
///
/// **Invalidation triggers:**
/// - `at` changes (user navigates to a different directory)
/// - `refresh_counter` increments (the source says the listing changed)
#[component]
fn DirectoryChildren(
    group: Group,
    root: Location,
    at: ReadSignal<Location>,
    depth: usize,
    refresh_counter: Signal<u32>,
) -> Element {
    // Watch expanded directories only (non-recursive) to avoid broad permission access.
    use_directory_watcher(at, refresh_counter);

    // Subscribe to the signal so Dioxus re-runs this component when the
    // counter increments (the source said the listing changed).
    let _ = refresh_counter.read();
    let listing = crate::sources::listing(&at());
    rsx! {
        ListingRows { group, root, listing, depth: depth + 1, refresh_counter }
    }
}

/// What a source listed under a row: its entries, or — while it has not
/// answered, or when it could not — a line saying so, in the source's own
/// words.
#[component]
fn ListingRows(
    group: Group,
    root: Location,
    listing: Listing,
    depth: usize,
    refresh_counter: Signal<u32>,
) -> Element {
    let note = |text: String, failed: bool| {
        rsx! {
            div {
                class: "left-sidebar-root-empty left-sidebar-tree-note",
                class: if failed { "failed" },
                style: "--tree-depth: {depth}",
                "{text}"
            }
        }
    };
    match listing {
        Listing::Ready(items) => rsx! {
            for item in items {
                FileTreeNode {
                    group,
                    root: root.clone(),
                    item,
                    depth,
                    refresh_counter,
                }
            }
        },
        Listing::Loading => note(t!("sidebar.explorer.loading").to_string(), false),
        Listing::Failed(message) => note(message, true),
    }
}

#[component]
fn FileTreeNode(
    group: Group,
    /// The root this row descends from. A folder drawn under two roots — or
    /// in both groups — is two rows, and each opens on its own.
    root: Location,
    /// What the row is, as its source listed it.
    item: Item,
    depth: usize,
    refresh_counter: Signal<u32>,
) -> Element {
    let mut state = use_context::<AppState>();

    let root_row = root.clone();
    let row = item.location.clone();
    // A row can be read, opened onto what is under it, or both — a page with
    // pages under it: the row reads it, and the chevron opens it.
    let is_dir = item.kind.is_container();
    let reads = item.kind.is_document();
    let is_expanded = state.sidebar.read().is_expanded(group, &root_row, &row);
    let show_all_files = state.sidebar.read().show_all_files;

    let name = item.name.clone();

    let is_markdown = item.kind.is_document() && item.markdown;

    // Hide non-markdown files if show_all_files is disabled
    if !shown_in_tree(&item, show_all_files) {
        return rsx! {};
    }

    let is_active = state.current_location().as_ref() == Some(&row);

    let is_keyboard_focused = panel_cursor_on(&state, group, &row);

    // How deep the row sits, not how far in it is drawn: the step is the
    // stylesheet's to choose.
    let indent_style = format!("--tree-depth: {depth}");

    // Right-click opens the shared, hoisted context menu. The node only *sets*
    // the menu state in AppState; `SidebarContextMenuHost` (rendered at the
    // app-container root) owns the action handlers and the rendering. Because
    // the menu lives outside this `refresh_counter`-keyed subtree, a watcher
    // remount can no longer unmount an open menu.
    let handle_context_menu = {
        let (row, root_row) = (row.clone(), root_row.clone());
        move |evt: Event<MouseData>| {
            let kind = if reads {
                SidebarItemKind::File
            } else {
                SidebarItemKind::Directory
            };
            open_tree_row_context_menu(
                state,
                (group, &root_row),
                &row,
                kind,
                SidebarRowRole::Entry,
                &evt,
            );
        }
    };

    rsx! {
        div {
            class: "left-sidebar-tree-node",
            class: if is_active { "active" },
            class: if is_keyboard_focused { "keyboard-focused" },

            // Full-row clickable design:
            // - Chevron: Expand/collapse (stops propagation)
            // - Folder/File icon+label: Expand/open (stops propagation)
            // This allows the entire row to be interactive while providing distinct
            // click areas for different actions.
            div {
                class: "left-sidebar-tree-node-content",
                style: "{indent_style}",
                oncontextmenu: handle_context_menu,
                onclick: {
                    let root_row = root_row.clone();
                    let row = row.clone();
                    move |_| {
                        // Click anywhere on the row: open what can be read, or toggle expansion
                        if reads {
                            state.open_from_panel(row.clone());
                        } else {
                            state.toggle_directory_expansion(group, &root_row, &row);
                        }
                    }
                },

                // Chevron: click to expand/collapse
                if is_dir {
                    span {
                        class: if is_expanded {
                            "left-sidebar-tree-chevron-wrapper expanded"
                        } else {
                            "left-sidebar-tree-chevron-wrapper"
                        },
                        onclick: {
                            let root_row = root_row.clone();
                            let row = row.clone();
                            move |evt| {
                                evt.stop_propagation();
                                state.toggle_directory_expansion(group, &root_row, &row);
                            }
                        },
                        Icon {
                            name: IconName::ChevronRight,
                            size: 16,
                            class: "left-sidebar-tree-chevron",
                        }
                    }
                } else {
                    span { class: "left-sidebar-tree-spacer" }
                }

                // Folder icon + label: click to expand/collapse
                if !reads {
                    span {
                        class: "left-sidebar-tree-dir-link",
                        onclick: {
                            let root_row = root_row.clone();
                            let row = row.clone();
                            move |evt| {
                                evt.stop_propagation();
                                state.toggle_directory_expansion(group, &root_row, &row);
                            }
                        },
                        Icon {
                            name: if is_expanded { IconName::FolderOpen } else { IconName::Folder },
                            size: 16,
                            class: "left-sidebar-tree-icon",
                        }
                        span {
                            class: "left-sidebar-tree-label",
                            "{name}"
                        }
                    }
                } else {
                    // File: icon + label, click to open
                    span {
                        class: "left-sidebar-tree-file-link",
                        onclick: {
                            let row = row.clone();
                            move |evt| {
                                evt.stop_propagation();
                                state.open_from_panel(row.clone());
                            }
                        },
                        Icon {
                            name: IconName::File,
                            size: 16,
                            class: "left-sidebar-tree-icon",
                        }
                        span {
                            class: "left-sidebar-tree-label",
                            class: if !is_markdown { "disabled" },
                            "{name}"
                        }
                    }
                }

                // The same controls, in the same order, at the same place as
                // every other row that offers a document. A tree row is not
                // history, so there is nothing here to forget — and a folder
                // has one thing a document does not: it can be stood in.
                RowActions { location: row.clone(), rootable: is_dir }
            }

            // Expanded directory children
            // DirectoryChildren is a separate component so that Dioxus's
            // component memoization skips re-rendering (and re-reading the
            // filesystem) when only unrelated state changes (the document, sidebar
            // toggles, etc.).
            if is_dir && is_expanded {
                DirectoryChildren { group, root: root.clone(), at: row.clone(), depth, refresh_counter }
            }
        }
    }
}

/// Hook to listen for changes to what is under a container, and refresh
fn use_directory_watcher(directory: ReadSignal<Location>, mut refresh_counter: Signal<u32>) {
    use_watch(
        directory,
        |at| crate::sources::watch_listing(&at),
        move |_| {
            tracing::trace!(directory = ?*directory.peek(), "Directory changed, triggering refresh");
            refresh_counter.set(refresh_counter() + 1);
        },
    );
}
