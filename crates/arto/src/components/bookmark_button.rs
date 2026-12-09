//! The control that stars a document, wherever a document is listed.

use arto_types::Location;
use dioxus::prelude::*;
use rust_i18n::t;

use crate::bookmarks::{toggle_bookmark, BOOKMARKS};
use crate::components::icon::{Icon, IconName};

/// Reusable bookmark toggle button
#[component]
pub fn BookmarkButton(
    /// The document to bookmark or unbookmark
    location: Location,
    /// Icon size in pixels (default: 14)
    #[props(default = 14)]
    size: u32,
) -> Element {
    // Re-render trigger for bookmark changes from other windows/components.
    // When BOOKMARKS announces a change, toggling this signal causes a re-render,
    // which re-evaluates `is_bookmarked` below with the current `location` prop.
    let mut bookmark_dirty = use_signal(|| false);
    use_future(move || async move {
        let mut rx = BOOKMARKS.subscribe();
        while rx.recv().await.is_ok() {
            bookmark_dirty.set(!bookmark_dirty());
        }
    });

    // Compute bookmark status from current location prop and current bookmarks.
    // This is re-evaluated when:
    // - `location` prop changes (component re-renders due to prop change)
    // - `bookmark_dirty` signal changes (bookmarks modified elsewhere)
    // Reading the signal here subscribes this component to its changes.
    let _ = *bookmark_dirty.read();
    let is_bookmarked = BOOKMARKS.read().contains(&location);

    let handle_click = {
        let location = location.clone();
        move |evt: Event<MouseData>| {
            evt.stop_propagation();
            toggle_bookmark(location.clone());
        }
    };

    let icon_name = if is_bookmarked {
        IconName::StarFilled
    } else {
        IconName::Star
    };

    // The panel's face is called Starred, and so is this: a control named
    // after a screen that no longer carries that name is a control the reader
    // has to translate.
    let title = if is_bookmarked {
        t!("bookmark_button.remove")
    } else {
        t!("bookmark_button.add")
    };

    let bookmarked_class = if is_bookmarked { "bookmarked" } else { "" };

    rsx! {
        button {
            class: "bookmark-button {bookmarked_class}",
            title: "{title}",
            draggable: false,
            onclick: handle_click,
            Icon { name: icon_name, size }
        }
    }
}
