//! Opening a link to another Markdown document, as written in the source
//! (`./other.md#section`), from any entry point: a click on the rendered
//! link, or the keyboard cursor's open-link action.

use dioxus::prelude::*;

use arto_types::Location;

use crate::link_target::{resolve_document_link, split_link_fragment};
use crate::scroll_anchor::ScrollAnchor;
use crate::state::AppState;

/// Where a document link opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkOpen {
    /// Follow it in this window, remembering `scroll_anchor` in the
    /// document's history so that going back lands where the reader was.
    Here { scroll_anchor: ScrollAnchor },
    /// Open it in a window of its own, leaving this one where it is.
    NewWindow,
}

/// Open `link`, relative to `current`, and scroll to its fragment once
/// the target has rendered. Returns `false` when the target cannot be
/// resolved, in which case nothing changes.
pub fn open_document_link(
    state: &mut AppState,
    current: &Location,
    link: &str,
    how: LinkOpen,
) -> bool {
    let (path, fragment) = split_link_fragment(link);

    if let Location::Remote(_) = current {
        // Its driver answers where the link leads, which takes a round trip;
        // the link is followed once it has, and one that leads nowhere does
        // nothing, as one to a file that is not there does.
        let clicked = Clicked::in_window(state, current);
        let (mut state, current, path) = (*state, current.clone(), path.to_string());
        crate::utils::task::spawn_detached(async move {
            match crate::link_target::resolve_link(current.clone(), path.clone()).await {
                // The reader may have gone elsewhere while the driver was
                // asked; following then would take them away from it.
                Some(_) if !clicked.still_applies(&state) => {
                    tracing::debug!(%current, path, "Dropping a link answered after the reader moved on")
                }
                Some(target) => follow(&mut state, &current, target, fragment, how),
                None => {
                    tracing::debug!(%current, path, "A link in a mounted document leads nowhere")
                }
            }
        });
        return true;
    }

    let Some(target) = resolve_document_link(current, path) else {
        tracing::warn!(%current, path, "Failed to resolve document link");
        return false;
    };
    follow(state, current, target, fragment, how);
    true
}

/// Where a link was clicked: the document, and the window's document
/// revision at that moment.
struct Clicked {
    location: Location,
    revision: u64,
}

impl Clicked {
    fn in_window(state: &AppState, location: &Location) -> Self {
        Self {
            location: location.clone(),
            revision: *state.document_revision.peek(),
        }
    }

    /// Whether the window still shows the document the link was clicked
    /// in, and has not moved since — not even away and back.
    fn still_applies(&self, state: &AppState) -> bool {
        *state.document_revision.peek() == self.revision
            && state.document.peek().location() == Some(&self.location)
    }
}

/// Go to `target`, where a link in `current` leads, and on to `fragment`.
fn follow(
    state: &mut AppState,
    current: &Location,
    target: Location,
    fragment: Option<String>,
    how: LinkOpen,
) {
    // A link into the document that is already open does not reload it,
    // so the scroll happens right away instead of after the next render.
    // The open file may have been recorded through a symlink, so compare
    // canonical paths.
    let current_canonical = match current {
        Location::Local(file) => {
            Location::Local(file.canonicalize().unwrap_or_else(|_| file.to_path_buf()))
        }
        Location::Remote(_) => current.clone(),
    };
    if matches!(how, LinkOpen::Here { .. }) && target == current_canonical {
        if let Some(fragment) = fragment {
            let _ = document::eval(&scroll_to_heading_js(&fragment));
        }
        return;
    }

    tracing::debug!(%target, "Opening document link");
    state.pending_scroll_fragment.set(fragment);
    match how {
        LinkOpen::NewWindow => {
            crate::window::create_main_window_sync(
                &dioxus::desktop::window(),
                crate::state::Document::new(target),
                crate::window::CreateMainWindowConfigParams::default(),
            );
        }
        LinkOpen::Here { scroll_anchor } => {
            state.save_current_scroll_anchor(scroll_anchor);
            state.navigate_to_file(target);
        }
    }
}

/// JavaScript that scrolls the heading with `id` into view, if it exists.
pub fn scroll_to_heading_js(id: &str) -> String {
    let id_json = serde_json::to_string(id).unwrap_or_else(|_| "null".to_string());
    format!("window.Arto?.scroll?.toHeading?.({id_json});")
}

#[cfg(test)]
mod tests {
    use super::*;
    use arto_types::RemoteLocation;

    fn with_state(f: impl FnOnce(AppState)) {
        fn app() -> Element {
            rsx! {}
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::APP, || f(AppState::default()));
    }

    fn wiki(key: &str) -> Location {
        Location::Remote(RemoteLocation::new("wiki", key))
    }

    #[test]
    fn a_link_answered_while_its_document_is_still_on_screen_is_followed() {
        with_state(|mut state| {
            state.update_document(|document| document.navigate_to(wiki("a")));
            let clicked = Clicked::in_window(&state, &wiki("a"));

            assert!(clicked.still_applies(&state));
        });
    }

    #[test]
    fn a_link_answered_after_the_reader_moved_on_is_dropped() {
        with_state(|mut state| {
            state.update_document(|document| document.navigate_to(wiki("a")));
            let clicked = Clicked::in_window(&state, &wiki("a"));

            state.update_document(|document| document.navigate_to(wiki("b")));
            assert!(!clicked.still_applies(&state));

            // Back on the same document is a newer move all the same.
            state.update_document(|document| document.navigate_to(wiki("a")));
            assert!(!clicked.still_applies(&state));
        });
    }
}
