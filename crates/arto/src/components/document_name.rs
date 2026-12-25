//! A document's name, as every list of documents draws it.

use crate::components::matched::Spans;
use arto_types::Location;
use dioxus::prelude::*;

/// A count that moves whenever a source learns a document's name, which may
/// be after the name was first drawn: read it where a name is drawn, so the
/// drawing follows.
pub fn use_names_learned() -> Signal<u64> {
    let mut names = use_signal(|| 0u64);
    use_future(move || async move {
        let mut learned = crate::sources::names_changed();
        while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =
            learned.recv().await
        {
            *names.write() += 1;
        }
    });
    names
}

/// `samples/README.md`, with the folder set a step quieter than the file.
///
/// The folder is only there to tell two documents of one name apart; at the
/// same weight as the name it reads as part of it, and the eye has to take the
/// whole string apart to find what it came for.
///
/// `query` marks the characters that found this row, for the lists that are
/// typed into. It is asked of the whole name — folder and file — because that
/// is what the reader sees, and the answer is then cut where the drawing is.
/// A row is found by its whole path and drawn as two components of it, so a
/// term that named a folder further up marks nothing here; the terms that
/// are in sight still mark what they found.
///
/// Nothing typed is the common case by far: every row of the tree is a name
/// drawn this way and none of them is being searched. So an empty query is
/// not "a match with no marks" but no matching at all, and the name is the
/// plain text it always was.
#[component]
pub fn DocumentName(location: Location, #[props(default)] query: String) -> Element {
    let _ = use_names_learned()();
    let (folder, name) = crate::utils::paths::split_name(&location);

    let query = crate::fuzzy::Query::new(&query);
    if query.is_empty() {
        return rsx! {
            if !folder.is_empty() {
                span { class: "document-folder", "{folder}" }
            }
            "{name}"
        };
    }

    let spans = query.highlight_path(&format!("{folder}{name}"));
    let (folder_spans, name_spans) = crate::fuzzy::split_spans(spans, folder.chars().count());

    rsx! {
        if !folder.is_empty() {
            span {
                class: "document-folder",
                Spans { spans: folder_spans }
            }
        }
        Spans { spans: name_spans }
    }
}
