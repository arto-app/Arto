//! Reading and updating the document a window is showing.
//!
//! # Testing note
//!
//! These methods read and write Dioxus `Signal`s, which panic outside a
//! running Dioxus runtime, so they are exercised through the app rather than
//! by unit tests. What can be tested without one lives on [`Document`]
//! itself, in the parent module.

use super::Document;
use crate::state::AppState;
use arto_types::Location;
use dioxus::prelude::*;

impl AppState {
    /// The document on screen, as a clone.
    pub fn document(&self) -> Document {
        self.document.read().clone()
    }

    /// Where the document on screen is, if anything is shown.
    pub fn current_location(&self) -> Option<Location> {
        self.document.read().location().cloned()
    }

    /// Change the document in place.
    pub fn update_document<F>(&mut self, update_fn: F)
    where
        F: FnOnce(&mut Document),
    {
        update_fn(&mut self.document.write());
        *self.document_revision.write() += 1;
    }

    /// [`Self::reload_document`], asked for by the reader: what a driver
    /// answered for the document on screen is asked for again rather than
    /// shown from what was kept.
    pub fn reload_document_afresh(&mut self) {
        if let Some(location) = self.current_location() {
            crate::mounts::forget(&location);
        }
        self.reload_document();
    }

    /// Read the document again from disk.
    ///
    /// Nothing about the document changes here; the viewer watches the
    /// counter and re-reads the file when it moves. The reader's place goes
    /// with it as the pending anchor, or the viewer would start at the top.
    ///
    /// A document that could not be shown is put back to being read, since
    /// the page that says so has no viewer to watch the counter: a file that
    /// has come back, or a source the reader has since signed in to, is
    /// asked for again.
    pub fn reload_document(&mut self) {
        let unreadable = matches!(
            self.document.peek().content,
            super::DocumentContent::FileError(_, _)
        );
        if unreadable {
            self.update_document(|document| {
                document.read_again();
            });
        }
        let position = *self.current_scroll_anchor.read();
        self.pending_scroll_anchor.set(Some(position));
        let current = *self.reload_trigger.read();
        self.reload_trigger.set(current + 1);
    }
}
