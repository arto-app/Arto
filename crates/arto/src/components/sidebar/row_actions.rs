//! What a listed document can be done to, without opening it.

use arto_types::Location;
use dioxus::prelude::*;
use rust_i18n::t;

use crate::components::bookmark_button::BookmarkButton;
use crate::components::icon::{Icon, IconName};
use crate::state::AppState;

/// What a listed document can be done to, without opening it.
///
/// Drawn only under the pointer — a row at rest is a name — and standing where
/// the clock was, so the row is the same width either way.
///
/// The star comes last, at the row's own edge. It is the one of the three that
/// is also drawn at rest, so it is the one that has to stay where it is when
/// the others arrive; put first, it would jump left the moment the pointer
/// touched the row.
#[component]
pub fn RowActions(
    location: Location,
    /// Whether this row can be forgotten.
    ///
    /// Forgetting drops a document from the reading history, so it is offered
    /// on rows that *are* history.
    #[props(default = false)]
    forgettable: bool,
    /// Whether every row of this list is bookmarked — the Starred face, and
    /// the places, which are the same list seen twice.
    ///
    /// There a star toggle would be a lit glyph on every row that has to be
    /// pressed to make something go away — which is a bin, drawn as a star. So
    /// it is drawn as a bin.
    #[props(default = false)]
    starred: bool,
    /// Whether this row is a folder, which can be made the one this window is
    /// in. A document cannot: it is read, not stood in.
    #[props(default = false)]
    rootable: bool,
    /// Whether this row is a root, which is the only kind of row with a folder
    /// *above* it that is not already drawn: everything under a root is in the
    /// tree, and the way out of the top of it is this.
    #[props(default = false)]
    root: bool,
    /// Whether this root is one of the places, rather than the folder this
    /// window is in. Going up moves whichever of the two the row belongs to.
    #[props(default = false)]
    place: bool,
) -> Element {
    let mut state = use_context::<AppState>();
    let mut copied = use_signal(|| false);
    // Going up and standing in a folder are for what is on this disk;
    // forgetting and starring are for any document.
    let path = crate::sources::local_path(&location).map(std::path::Path::to_path_buf);
    let url = crate::sources::url(&location);
    // A file's path, or else the page its source shows it on.
    let copied_text = match (&path, &url) {
        (Some(path), _) => Some((
            path.to_string_lossy().into_owned(),
            t!("sidebar.row_actions.copy_path").to_string(),
        )),
        (None, Some(url)) => Some((url.clone(), t!("sidebar.row_actions.copy_link").to_string())),
        (None, None) => None,
    };

    rsx! {
        div {
            class: "left-sidebar-row-actions",

            // Going up moves the row, not some other row: a place becomes its
            // parent and keeps its position on the list, and the window's own
            // folder becomes its parent. A single arrow that changed the group
            // below the one it was drawn in left the row it was pressed on
            // sitting exactly where it was.
            if let Some(path) = path.as_ref().filter(|path| root && path.parent().is_some()) {
                button {
                    class: "left-sidebar-row-action",
                    title: if place { t!("sidebar.row_actions.move_place_up").to_string() } else { t!("sidebar.row_actions.go_up").to_string() },
                    onclick: {
                        let path = path.clone();
                        move |evt: Event<MouseData>| {
                            evt.stop_propagation();
                            state.move_root_up(&path, place);
                        }
                    },
                    Icon { name: IconName::FolderUp, size: 12 }
                }
            }

            if let Some(path) = path.as_ref().filter(|_| rootable) {
                button {
                    class: "left-sidebar-row-action",
                    title: t!("sidebar.row_actions.make_root").to_string(),
                    onclick: {
                        let path = path.clone();
                        move |evt: Event<MouseData>| {
                            evt.stop_propagation();
                            state.add_root(&path);
                        }
                    },
                    Icon { name: IconName::FolderOpen, size: 12 }
                }
            }

            if let Some(url) = url {
                button {
                    class: "left-sidebar-row-action",
                    title: t!("sidebar.row_actions.open_in_browser").to_string(),
                    onclick: move |evt: Event<MouseData>| {
                        evt.stop_propagation();
                        crate::utils::file_operations::open_in_browser(&url);
                    },
                    Icon { name: IconName::ExternalLink, size: 12 }
                }
            }

            if let Some((text, title)) = copied_text {
            button {
                class: "left-sidebar-row-action",
                class: if copied() { "copied" },
                title,
                onclick: {
                    move |evt: Event<MouseData>| {
                        evt.stop_propagation();
                        crate::utils::clipboard::copy_text(&text);
                        copied.set(true);
                        spawn(async move {
                            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                            copied.set(false);
                        });
                    }
                },
                Icon {
                    name: if copied() { IconName::Check } else { IconName::Copy },
                    size: 12,
                }
            }
            }

            // Nothing is lost by forgetting a row — reading the document
            // again brings it back — so it is no louder than the rest.
            if forgettable {
                button {
                    class: "left-sidebar-row-action",
                    title: t!("sidebar.row_actions.forget").to_string(),
                    onclick: {
                        let location = location.clone();
                        move |evt: Event<MouseData>| {
                            evt.stop_propagation();
                            crate::visits::forget_visit(&location);
                        }
                    },
                    Icon { name: IconName::Trash, size: 12 }
                }
            }

            if starred {
                button {
                    class: "left-sidebar-row-action left-sidebar-row-action-shown",
                    title: if place { t!("sidebar.row_actions.remove_from_places").to_string() } else { t!("sidebar.row_actions.remove_from_starred").to_string() },
                    onclick: {
                        let location = location.clone();
                        move |evt: Event<MouseData>| {
                            evt.stop_propagation();
                            crate::bookmarks::toggle_bookmark(location.clone());
                        }
                    },
                    Icon { name: IconName::Trash, size: 12 }
                }
            } else {
                BookmarkButton { location: location.clone(), size: 12 }
            }
        }
    }
}
