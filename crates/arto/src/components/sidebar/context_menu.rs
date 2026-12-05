use arto_types::Location;
use std::path::{Path, PathBuf};

use crate::components::popover::Popover;
use dioxus::prelude::*;
use rust_i18n::t;

use crate::bookmarks::BOOKMARKS;
use crate::components::context_menu::{clamp_menu_position, ContextMenuItem, ContextMenuSeparator};
use crate::components::icon::IconName;
use crate::keybindings::{shortcut_hint_for_context_action, KeyContext};
use crate::state::AppState;
use crate::utils::file_operations;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SidebarItemKind {
    File,
    Directory,
}

impl SidebarItemKind {
    /// Whether this entry is a directory.
    pub fn is_dir(self) -> bool {
        matches!(self, Self::Directory)
    }
}

/// Where the row the menu was raised on sits, which is a different question
/// from what it holds.
///
/// A root is the one row whose parent folder is not already drawn above it, so
/// it is the only row where going up is an offer worth making — and the one
/// row where rooting the tree at it would be nothing at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRowRole {
    /// A row inside a tree, or a listed document.
    Entry,
    /// The top of the tree this window is standing in.
    CurrentRoot,
    /// The top of one of the bookmarked trees.
    PlaceRoot,
}

impl SidebarRowRole {
    /// Whether this row heads a tree rather than sitting inside one.
    pub fn is_root(self) -> bool {
        !matches!(self, Self::Entry)
    }
}

/// The folder this row can be moved up to, when moving up means anything on it.
pub(super) fn folder_above(path: &Path, role: SidebarRowRole) -> Option<PathBuf> {
    if !role.is_root() {
        return None;
    }
    path.parent().map(Path::to_path_buf)
}

/// Estimated width of the context menu (CSS `min-width: 200px` + padding/border).
const MENU_WIDTH: i32 = 220;
/// Estimated height of the tallest menu variant (a directory with every section).
const MENU_HEIGHT: i32 = 360;
/// Gap kept between the menu and the viewport edge.
const VIEWPORT_MARGIN: i32 = 8;

/// Complete state for the hoisted sidebar file-tree context menu.
///
/// This lives in [`crate::state::AppState`] as a single `Option` and is rendered
/// exactly once at the `app-container` root by
/// [`SidebarContextMenuHost`].
/// Keeping it out of the file-tree subtree means watcher-driven remounts (keyed
/// on `sidebar_refresh_counter`) can no longer unmount an open menu.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarContextMenuData {
    /// Viewport-clamped top-left origin, in unscaled CSS pixels.
    pub position: (i32, i32),
    pub location: Location,
    pub kind: SidebarItemKind,
    pub role: SidebarRowRole,
}

/// Raise the panel's menu on a row, wherever the row is drawn.
///
/// The menu is rendered once at the window's root rather than inside the list
/// that asked for it, so a list rebuilding itself under an open menu cannot
/// take it away. This is what a row does to ask for it.
pub fn open_row_context_menu(
    mut state: AppState,
    location: &Location,
    kind: SidebarItemKind,
    role: SidebarRowRole,
    evt: &Event<MouseData>,
) {
    evt.prevent_default();
    evt.stop_propagation();

    let cursor = {
        let coords = evt.data().client_coordinates();
        (coords.x as i32, coords.y as i32)
    };
    let viewport = {
        let size = *state.size.read();
        (size.width as i32, size.height as i32)
    };
    state
        .sidebar_context_menu
        .set(Some(SidebarContextMenuData::new(
            cursor,
            viewport,
            location.clone(),
            kind,
            role,
        )));
}

impl SidebarContextMenuData {
    /// Build menu state from a raw cursor position, clamped to the viewport.
    pub fn new(
        cursor: (i32, i32),
        viewport: (i32, i32),
        location: impl Into<Location>,
        kind: SidebarItemKind,
        role: SidebarRowRole,
    ) -> Self {
        let position =
            clamp_menu_position(cursor, (MENU_WIDTH, MENU_HEIGHT), viewport, VIEWPORT_MARGIN);
        Self {
            position,
            location: location.into(),
            kind,
            role,
        }
    }
}

/// Whether a snapshotted context-menu action may still act on `path`.
///
/// The hoisted menu lives outside the watcher-keyed file tree, so it stays open
/// when a filesystem event deletes or renames its target. Path-dependent actions
/// (open, change root, reveal) must re-check existence at click time before
/// acting on a possibly-stale snapshot.
pub(super) fn context_action_should_proceed(path: &Path) -> bool {
    path.exists()
}

#[component]
pub fn SidebarContextMenu(
    position: (i32, i32),
    location: Location,
    kind: SidebarItemKind,
    role: SidebarRowRole,
    on_close: EventHandler<()>,
    on_open: EventHandler<()>,
    on_open_in_new_window: EventHandler<()>,
    on_go_to_parent: EventHandler<()>,
    on_change_root_directory: EventHandler<()>,
    on_toggle_bookmark: EventHandler<()>,
    on_copy_path: EventHandler<()>,
    on_reveal_in_finder: EventHandler<()>,
    on_copy_url: EventHandler<()>,
    on_open_url: EventHandler<()>,
    on_reload: EventHandler<()>,
) -> Element {
    let shortcut = |action| shortcut_hint_for_context_action(KeyContext::Sidebar, action);

    let is_file = kind == SidebarItemKind::File;
    let is_bookmarked = BOOKMARKS.read().contains(&location);
    // What only a file has — a folder above it, a path, a place in the
    // Finder — is offered for a file only.
    let path = crate::utils::paths::local_path(&location);
    // A mounted folder is not somewhere to stand, nor a place to keep: only
    // its documents can be read or starred.
    let offers_document_actions = path.is_some() || is_file;
    let url = crate::mounts::url(&location);

    // Dynamic labels based on item kind
    let open_label = if is_file {
        t!("sidebar.context_menu.open_file").to_string()
    } else {
        t!("sidebar.context_menu.open_directory").to_string()
    };
    let copy_path_label = if is_file {
        t!("sidebar.context_menu.copy_file_path").to_string()
    } else {
        t!("sidebar.context_menu.copy_directory_path").to_string()
    };
    let bookmark_label = match (is_file, is_bookmarked) {
        (true, true) => t!("sidebar.context_menu.remove_from_starred"),
        (true, false) => t!("sidebar.context_menu.add_to_starred"),
        (false, true) => t!("sidebar.context_menu.remove_from_places"),
        (false, false) => t!("sidebar.context_menu.add_to_places"),
    };

    rsx! {
        Popover {
            backdrop_class: "context-menu-backdrop",
            class: "context-menu",
            style: format!("left: {}px; top: {}px;", position.0, position.1),
            contain_clicks: true,
            on_close,

            // A root is already open — it is the thing being looked at — so
            // what it is missing is the way out of the top of it. The folder
            // above a root is the only one the tree does not already draw.
            if role.is_root() {
                if path.and_then(|path| folder_above(path, role)).is_some() {
                    ContextMenuItem {
                        label: if role == SidebarRowRole::PlaceRoot {
                            t!("sidebar.context_menu.move_place_up").to_string()
                        } else {
                            t!("sidebar.context_menu.go_to_parent").to_string()
                        },
                        shortcut: if role == SidebarRowRole::CurrentRoot {
                            shortcut("directory.parent")
                        } else {
                            None
                        },
                        icon: Some(IconName::FolderUp),
                        on_click: move |_| on_go_to_parent.call(()),
                    }
                }
            } else if offers_document_actions {
                ContextMenuItem {
                    label: open_label,
                    icon: Some(if is_file { IconName::File } else { IconName::FolderOpen }),
                    on_click: move |_| on_open.call(()),
                }
            }

            // Rooting the tree at the folder it is already rooted at is no
            // offer, so the window's own folder is the one row without it.
            if !is_file && role != SidebarRowRole::CurrentRoot && path.is_some() {
                ContextMenuItem {
                    label: t!("sidebar.context_menu.change_root").to_string(),
                    shortcut: shortcut("cursor.enter"),
                    icon: Some(IconName::FolderOpen),
                    on_click: move |_| on_change_root_directory.call(()),
                }
            }

            if offers_document_actions {
                ContextMenuItem {
                    label: t!("sidebar.context_menu.open_in_new_window").to_string(),
                    icon: Some(IconName::AppWindow),
                    on_click: move |_| on_open_in_new_window.call(()),
                }

                ContextMenuSeparator {}
            }

            // A folder that is kept is one of the places; a document that is
            // kept is one of the stars. One list, two names, and the row says
            // which of them it is about.
            if offers_document_actions {
            ContextMenuItem {
                label: bookmark_label,
                icon: Some(if is_file {
                    if is_bookmarked { IconName::StarFilled } else { IconName::Star }
                } else {
                    IconName::Bookmark
                }),
                on_click: move |_| on_toggle_bookmark.call(()),
            }

            ContextMenuSeparator {}
            }

            if path.is_some() {
            ContextMenuItem {
                label: copy_path_label,
                shortcut: shortcut("clipboard.copy_file_path"),
                icon: Some(IconName::Copy),
                on_click: move |_| on_copy_path.call(()),
            }

            ContextMenuItem {
                label: t!("sidebar.context_menu.reveal_in_finder").to_string(),
                shortcut: shortcut("file.reveal_in_finder"),
                icon: Some(IconName::Folder),
                on_click: move |_| on_reveal_in_finder.call(()),
            }

            ContextMenuSeparator {}
            }

            // Where the source itself shows it, when its driver said.
            if url.is_some() {
                ContextMenuItem {
                    label: t!("sidebar.context_menu.open_in_browser").to_string(),
                    icon: Some(IconName::ExternalLink),
                    on_click: move |_| on_open_url.call(()),
                }

                ContextMenuItem {
                    label: t!("sidebar.context_menu.copy_source_url").to_string(),
                    icon: Some(IconName::Link),
                    on_click: move |_| on_copy_url.call(()),
                }

                ContextMenuSeparator {}
            }

            ContextMenuItem {
                label: t!("sidebar.context_menu.reload").to_string(),
                shortcut: shortcut("window.reload"),
                icon: Some(IconName::Refresh),
                on_click: move |_| on_reload.call(()),
            }
        }
    }
}

/// Renders the left-sidebar file-tree context menu once, at the app-container
/// root, driven by `AppState::sidebar_context_menu`.
///
/// # Why hoisted here
///
/// The file tree is keyed on `AppState::sidebar_refresh_counter`, which the
/// directory watcher bumps on every filesystem event. Rendering the menu inside
/// a tree node meant a watcher-driven remount destroyed the node — and the open
/// menu with it. Hosting the menu here, outside every keyed subtree, makes it
/// independent of those remounts: tree nodes only *set* the menu state, and this
/// host owns every action handler.
#[component]
pub fn SidebarContextMenuHost() -> Element {
    let mut state = use_context::<AppState>();

    // Subscribe to the menu state; render nothing while the menu is closed.
    let Some(data) = state.sidebar_context_menu.read().clone() else {
        return rsx! {};
    };

    let location = data.location.clone();
    let is_dir = data.kind.is_dir();
    let role = data.role;

    // The snapshotted target may have been deleted or renamed while the menu
    // stayed open; an action that reads the filesystem closes as a no-op
    // rather than acting on a stale path.
    let handle_open = guarded(state, location.clone(), move |mut state, location| {
        match (location, is_dir) {
            (Location::Local(path), true) => state.add_root(path),
            (Location::Local(_), false) | (Location::Remote(_), false) => {
                state.open_from_panel(location.clone())
            }
            // A mounted folder opens in the tree, not as a root.
            (Location::Remote(_), true) => {}
        }
    });

    // Unguarded by existence, unlike the actions that read the filesystem:
    // a root whose folder was deleted while the menu was open is exactly the
    // root that has to be got out of. The same arrow on the row itself has
    // never asked either.
    let handle_go_to_parent = {
        let location = location.clone();
        move |_| {
            if let Some(path) = crate::utils::paths::local_path(&location) {
                state.move_root_up(path, role == SidebarRowRole::PlaceRoot);
            }
            state.close_sidebar_context_menu();
        }
    };

    let handle_change_root_directory = guarded_file(state, location.clone(), |mut state, path| {
        state.add_root(path)
    });

    let handle_open_in_new_window = guarded(state, location.clone(), move |_, location| {
        let (document, directory) = match (location, is_dir) {
            (Location::Local(path), true) => {
                (crate::state::Document::default(), Some(path.to_path_buf()))
            }
            (Location::Local(path), false) => (
                crate::state::Document::new(path),
                path.parent().map(|p| p.to_path_buf()),
            ),
            (Location::Remote(_), false) => (crate::state::Document::new(location.clone()), None),
            (Location::Remote(_), true) => return,
        };
        let params = crate::window::main::CreateMainWindowConfigParams {
            directory,
            ..Default::default()
        };
        crate::window::create_main_window_sync(&dioxus::desktop::window(), document, params);
    });

    let handle_copy_path = {
        let location = location.clone();
        move |_| {
            if let Some(path) = crate::utils::paths::local_path(&location) {
                crate::utils::clipboard::copy_text(path.to_string_lossy());
            }
            state.close_sidebar_context_menu();
        }
    };

    let handle_reveal_in_finder = guarded_file(state, location.clone(), |_, path| {
        file_operations::reveal_in_finder(path)
    });

    let handle_copy_url = {
        let location = location.clone();
        move |_| {
            if let Some(url) = crate::mounts::url(&location) {
                crate::utils::clipboard::copy_text(url);
            }
            state.close_sidebar_context_menu();
        }
    };

    let handle_open_url = {
        let location = location.clone();
        move |_| {
            if let Some(url) = crate::mounts::url(&location) {
                if let Err(error) = open::that_detached(&url) {
                    tracing::warn!(%url, %error, "Failed to open the source's page");
                }
            }
            state.close_sidebar_context_menu();
        }
    };

    let handle_reload = {
        let location = location.clone();
        move |_| {
            match &location {
                Location::Local(_) => {}
                // Redrawing alone would answer from what was kept, and a
                // driver that never says what changed would never show the
                // new pages.
                Location::Remote(remote) => crate::mounts::MOUNTS.forget_listings(&remote.mount),
            }
            state.bump_sidebar_refresh();
            state.close_sidebar_context_menu();
        }
    };

    let handle_toggle_bookmark = {
        let location = location.clone();
        move |_| {
            crate::bookmarks::toggle_bookmark(location.clone());
            state.close_sidebar_context_menu();
        }
    };

    rsx! {
        SidebarContextMenu {
            position: data.position,
            location: location.clone(),
            kind: data.kind,
            role,
            on_close: move |_| state.close_sidebar_context_menu(),
            on_open: handle_open,
            on_open_in_new_window: handle_open_in_new_window,
            on_go_to_parent: handle_go_to_parent,
            on_change_root_directory: handle_change_root_directory,
            on_toggle_bookmark: handle_toggle_bookmark,
            on_copy_path: handle_copy_path,
            on_reveal_in_finder: handle_reveal_in_finder,
            on_copy_url: handle_copy_url,
            on_open_url: handle_open_url,
            on_reload: handle_reload,
        }
    }
}

/// A menu action on `location` that runs only while it is still there, and
/// closes the menu either way. A mounted document is not looked for: that
/// would mean asking its driver.
fn guarded(
    mut state: AppState,
    location: Location,
    action: impl Fn(AppState, &Location) + 'static,
) -> impl FnMut(()) + 'static {
    move |_| {
        let proceed = match &location {
            Location::Local(path) => context_action_should_proceed(path),
            Location::Remote(_) => true,
        };
        if proceed {
            action(state, &location);
        }
        state.close_sidebar_context_menu();
    }
}

/// [`guarded`], for an action only a file has.
fn guarded_file(
    state: AppState,
    location: Location,
    action: impl Fn(AppState, &Path) + 'static,
) -> impl FnMut(()) + 'static {
    guarded(state, location, move |state, location| {
        if let Some(path) = crate::utils::paths::local_path(location) {
            action(state, path);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_action_proceeds_only_for_existing_paths() {
        // Existing target: the action may proceed.
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("note.md");
        std::fs::write(&existing, "content").unwrap();
        assert!(context_action_should_proceed(&existing));

        // Vanished target (deleted/renamed while the menu was open): no-op.
        let missing = dir.path().join("gone.md");
        assert!(!context_action_should_proceed(&missing));
    }

    #[test]
    fn only_a_root_can_be_moved_to_the_folder_above() {
        // Every other row already has the folder above it on screen.
        assert_eq!(folder_above(Path::new("/a/b"), SidebarRowRole::Entry), None);
        assert_eq!(
            folder_above(Path::new("/a/b"), SidebarRowRole::CurrentRoot),
            Some(PathBuf::from("/a"))
        );
        assert_eq!(
            folder_above(Path::new("/a/b"), SidebarRowRole::PlaceRoot),
            Some(PathBuf::from("/a"))
        );
    }

    #[test]
    fn the_top_of_the_filesystem_has_nothing_above_it() {
        assert_eq!(
            folder_above(Path::new("/"), SidebarRowRole::CurrentRoot),
            None
        );
    }

    #[test]
    fn new_clamps_the_position_at_a_corner() {
        // Clamping through the public constructor.
        let data = SidebarContextMenuData::new(
            (10_000, 10_000),
            (1000, 800),
            PathBuf::from("/tmp/example.md"),
            SidebarItemKind::File,
            SidebarRowRole::Entry,
        );
        assert_eq!(
            data.position,
            (
                1000 - VIEWPORT_MARGIN - MENU_WIDTH,
                800 - VIEWPORT_MARGIN - MENU_HEIGHT
            )
        );
    }
}
