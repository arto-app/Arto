//! The panel's keyboard: which face is showing, where the cursor is in it,
//! and what happens to the row it is on.

use super::*;
use rust_i18n::t;

/// Clone sidebar data needed for cursor navigation, releasing the read guard.
///
/// The rows the panel is drawing, in the order it draws them.
///
/// One list per face, and the cursor walks whichever is on screen — the same
/// keys, over a tree, a history or a set of stars. What is folded away counts:
/// a cursor on a row nobody can see is a cursor nobody can follow.
pub(super) fn panel_items(state: &AppState) -> Vec<crate::state::PanelRow> {
    match state.sidebar.peek().face {
        crate::state::Face::Places => {
            let mut items = match extract_sidebar_data(state) {
                Some(tree) => sidebar_cursor::visible_items_in_roots(
                    &tree.roots,
                    &tree.expanded,
                    tree.show_all_files,
                ),
                None => Vec::new(),
            };
            // The mounts come after the folders, as the tree draws them.
            let mounts: Vec<&'static str> = crate::mounts::configured()
                .iter()
                .map(|mount| crate::mounts::intern(&mount.id))
                .collect();
            let expanded = state.sidebar.peek().expanded_dirs.clone();
            items.extend(sidebar_cursor::visible_mount_items(
                &mounts,
                &expanded,
                &crate::mounts::root_entry,
                &crate::mounts::cached_children,
            ));
            items
        }
        crate::state::Face::Recent => {
            let folded = state.sidebar.peek().recent_collapsed.clone();
            crate::visits::VISITS
                .read()
                .grouped(chrono::Local::now())
                .into_iter()
                .filter(|(bucket, _)| !folded.contains(&bucket.heading()))
                // Named by the day as well as by the path: a document read on
                // two days is a row under each, and a cursor that knew only
                // the path would find the first of them wherever it was and
                // never walk past it.
                .flat_map(|(bucket, visits)| {
                    visits.into_iter().map(move |visit| {
                        (crate::state::Group::Day(bucket), visit.location.clone())
                    })
                })
                .collect()
        }
        crate::state::Face::Starred => crate::bookmarks::BOOKMARKS
            .read()
            .items
            .iter()
            .filter(|bookmark| !bookmark.is_dir())
            .map(|bookmark| (crate::state::Group::Flat, bookmark.location.clone()))
            .collect(),
        // One row per document, however many of its lines link here: the
        // lines are drawn under it, and the row opens at the first of them.
        crate::state::Face::Links => backlinks(state)
            .map(|found| {
                found
                    .sources
                    .iter()
                    .map(|source| (crate::state::Group::Flat, Location::from(&source.path)))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// What the Links face is showing, if it has anything to show.
fn backlinks(state: &AppState) -> Option<std::sync::Arc<crate::backlinks::Backlinks>> {
    let (root, target) = state.backlinks_scope()?;
    crate::backlinks::lookup(&root, &target)
}

/// Open a document picked out of the panel — at the first line that links
/// here, when the row is one of the Links face's.
fn open_row_document(state: &mut AppState, location: &Location) {
    if state.sidebar.peek().face == crate::state::Face::Links {
        let line = backlinks(state).and_then(|found| {
            found
                .sources
                .iter()
                .find(|source| Location::from(&source.path) == *location)
                .and_then(crate::backlinks::Source::first_line)
        });
        if let Some(line) = line {
            state.open_from_panel_at(location.clone(), line);
            return;
        }
    }
    state.open_from_panel(location.clone());
}

/// Put the cursor on the first row, if it is not on one already.
pub(super) fn rest_cursor(state: &mut AppState) {
    let items = panel_items(state);
    let resting = state
        .panel_cursor
        .peek()
        .as_ref()
        .is_some_and(|at| items.contains(at));
    if !resting {
        state.panel_cursor.set(items.first().cloned());
    }
}

/// Show a face and take the keyboard to it, cursor and all — or put the panel
/// away, if that is where the keyboard already is.
///
/// Asking for the face you are already in is asking to leave: one key opens
/// the list and closes it again, which is what a reader means by pressing it
/// twice. Asking for a different face while in the panel only changes faces.
pub(super) fn face_to(state: &mut AppState, face: crate::state::Face) {
    let already_here =
        *state.focused_panel.read() == FocusedPanel::Panel && state.sidebar.peek().face == face;
    if already_here {
        state.hide_panel();
        return;
    }
    state.focus_face(face);
    rest_cursor(state);
    scroll_cursor_into_view();
}

/// Step along the rail to the next face.
pub(super) fn step_face(state: &mut AppState, forward: bool) {
    state.step_face(forward);
    rest_cursor(state);
    scroll_cursor_into_view();
}

/// Which root of its own group the cursor's row descends from.
fn root_of(state: &AppState, row: &crate::state::PanelRow) -> Location {
    let (group, location) = row;
    if let Location::Remote(remote) = location {
        return crate::mounts::mount_row(&remote.mount);
    }
    let roots = extract_sidebar_data(state)
        .map(|tree| tree.roots)
        .unwrap_or_default();
    roots
        .into_iter()
        .find(|(row_group, root)| {
            row_group == group
                && match location {
                    Location::Local(path) => path.starts_with(root),
                    Location::Remote(_) => false,
                }
        })
        .map(|(_, root)| Location::Local(root))
        .unwrap_or_else(|| location.clone())
}

/// What the tree is drawing, as the cursor needs to see it.
pub(super) struct TreeShape {
    /// Every root the tree draws, in the order it draws them, each with the
    /// group it is drawn in.
    roots: Vec<(crate::state::Group, std::path::PathBuf)>,
    /// The rows that are open — see [`crate::state::Sidebar::expanded_dirs`].
    expanded: std::collections::HashSet<crate::state::TreeRow>,
    show_all_files: bool,
}

/// The tree's shape, if it has any root at all.
pub(super) fn extract_sidebar_data(state: &AppState) -> Option<TreeShape> {
    use crate::state::Group;

    let sidebar = state.sidebar.read();
    // The window's own folder first, which is the order the tree draws them.
    let roots: Vec<_> = sidebar
        .roots
        .temps()
        .iter()
        .map(|root| (Group::Current, root.clone()))
        .chain(
            sidebar
                .roots
                .places()
                .iter()
                .map(|root| (Group::Bookmark, root.clone())),
        )
        .collect();
    (!roots.is_empty()).then(|| TreeShape {
        roots,
        expanded: sidebar.expanded_dirs.clone(),
        show_all_files: sidebar.show_all_files,
    })
}

pub(super) enum CursorDirection {
    Down,
    Up,
}

pub(super) fn dispatch_cursor_move(state: &mut AppState, direction: CursorDirection) {
    if *state.focused_panel.read() != FocusedPanel::Panel {
        return;
    }
    let items = panel_items(state);
    if items.is_empty() {
        return;
    }
    let current = state.panel_cursor.read().clone();
    let next = match direction {
        CursorDirection::Down => sidebar_cursor::move_down(&current, &items),
        CursorDirection::Up => sidebar_cursor::move_up(&current, &items),
    };
    state.panel_cursor.set(next);
    scroll_cursor_into_view();
}

/// cursor.enter — "Enter into": directory → set as root, file → open, heading → scroll to.
pub(super) fn dispatch_cursor_enter(state: &mut AppState) {
    let panel = *state.focused_panel.read();
    match panel {
        FocusedPanel::Panel => {
            let Some((_, location)) = state.panel_cursor.read().clone() else {
                return;
            };
            match &location {
                Location::Local(path) if path.is_dir() => state.add_root(path),
                Location::Local(path) => {
                    if path.exists() {
                        open_row_document(state, &location);
                    }
                }
                // A mounted folder is not somewhere to stand: it opens in
                // the tree, as it does for `cursor.open`.
                Location::Remote(_) => open_panel_row(state),
            }
        }
        FocusedPanel::Content => {}
    }
}

/// cursor.open — "Open/expand": directory → expand tree, file → open, heading → scroll to.
pub(super) fn dispatch_cursor_open(state: &mut AppState) {
    let panel = *state.focused_panel.read();
    match panel {
        FocusedPanel::Panel => open_panel_row(state),
        FocusedPanel::Content => {}
    }
}

/// Open what the cursor is on: a document is read, a folder opens onto its
/// contents with the cursor on the first of them.
pub(super) fn open_panel_row(state: &mut AppState) {
    let Some(row) = state.panel_cursor.read().clone() else {
        return;
    };
    let (group, location) = row.clone();

    match &location {
        Location::Local(path) if !path.is_dir() => {
            if path.exists() {
                open_row_document(state, &location);
            }
            return;
        }
        Location::Local(_) => {}
        Location::Remote(remote) => {
            let (kind, document) = mounted_row(remote);
            // A page with pages under it is read, and opened in the tree
            // as well, so the cursor can go on into it.
            if kind.is_some_and(|kind| kind.is_document()) {
                open_row_document(state, &document);
            }
            if !kind.is_none_or(|kind| kind.is_container()) {
                return;
            }
        }
    }

    let root = root_of(state, &row);
    if !state.sidebar.peek().is_expanded(group, &root, &location) {
        state.toggle_directory_expansion(group, &root, &location);
    }
    let items = panel_items(state);
    let next = items
        .iter()
        .position(|item| item == &row)
        .and_then(|at| items.get(at + 1).cloned());
    if let Some(next) = next {
        state.panel_cursor.set(Some(next));
        scroll_cursor_into_view();
    }
}

pub(super) fn dispatch_cursor_collapse(state: &mut AppState) {
    if *state.focused_panel.read() != FocusedPanel::Panel {
        return;
    }
    let Some(row) = state.panel_cursor.read().clone() else {
        return;
    };
    let (group, location) = row.clone();
    let root = root_of(state, &row);
    let is_dir = match &location {
        Location::Local(path) => path.is_dir(),
        Location::Remote(remote) => mounted_kind(remote).is_none_or(|kind| kind.is_container()),
    };
    if is_dir && state.sidebar.peek().is_expanded(group, &root, &location) {
        state.toggle_directory_expansion(group, &root, &location);
        return;
    }
    // Out of a folder is up to the one holding it, where the list has one.
    let items = panel_items(state);
    if let Some(parent) = sidebar_cursor::find_parent_dir(&row, &items) {
        state.panel_cursor.set(Some(parent));
        scroll_cursor_into_view();
    }
}

pub(super) fn toggle_bookmark_on_cursor_or_current(state: &mut AppState) {
    let target = get_bookmark_target(state).or_else(|| get_current_location(state));
    let Some(location) = target else { return };

    let is_bookmarked = crate::bookmarks::toggle_bookmark(location);
    if is_bookmarked {
        show_action_feedback(&t!("keybindings.feedback.bookmarked"));
    } else {
        show_action_feedback(&t!("keybindings.feedback.bookmark_removed"));
    }
}

pub(super) fn get_bookmark_target(state: &AppState) -> Option<Location> {
    match *state.focused_panel.read() {
        FocusedPanel::Panel => state
            .panel_cursor
            .read()
            .clone()
            .map(|(_, location)| location),
        FocusedPanel::Content => None,
    }
}

/// Add the folder above the first root beside it.
///
/// Walking the root itself is gone: a root's parent is added alongside it now
/// rather than replacing it, and the tree holds several roots at once, so
/// there is no single "current directory" to step through.
pub(super) fn add_parent_of_primary_root(state: &mut AppState) {
    let parent = state
        .sidebar
        .read()
        .primary_root()
        .and_then(|root| root.parent().map(|p| p.to_path_buf()));
    if let Some(parent) = parent {
        state.add_root(parent);
    }
}

pub(super) fn toggle_show_all_files(state: &mut AppState) {
    let current = state.sidebar.read().show_all_files;
    state.sidebar.write().show_all_files = !current;
}

pub(super) fn set_parent_of_current_file_as_root(state: &mut AppState) {
    let Some(location) = get_current_location(state) else {
        return;
    };
    let file = match location {
        Location::Local(file) => file,
        // A mounted document is in no folder on this disk.
        Location::Remote(_) => return,
    };
    let Some(parent) = file.parent() else {
        return;
    };
    state.add_root(parent);
}

/// What a mounted row is, as far as its listing said.
fn mounted_kind(remote: &arto_types::RemoteLocation) -> Option<arto_driver::EntryKind> {
    mounted_row(remote).0
}

/// What a mounted row is, and the document it reads when it is one. The
/// mount's own row is the top of the source, whose key is its driver's.
fn mounted_row(remote: &arto_types::RemoteLocation) -> (Option<arto_driver::EntryKind>, Location) {
    let location = Location::Remote(remote.clone());
    if crate::mounts::mount_row(&remote.mount) != location {
        return (crate::mounts::MOUNTS.kind(remote), location);
    }
    let root = crate::mounts::root_entry(&remote.mount);
    let kind = crate::mounts::root_row_kind(root.as_ref());
    let document = root.map_or(location, |root| {
        Location::Remote(arto_types::RemoteLocation::new(&remote.mount, root.key))
    });
    (Some(kind), document)
}
