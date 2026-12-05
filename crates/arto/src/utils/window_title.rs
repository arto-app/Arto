use crate::state::DocumentContent;
use arto_types::Location;
use rust_i18n::t;
use std::borrow::Cow;

/// Extract the document's name, returning "Unknown" if unavailable
fn extract_filename(location: &Location) -> Cow<'_, str> {
    match location {
        Location::Local(path) => path
            .file_name()
            .and_then(|n| n.to_str())
            .map_or_else(|| t!("app.window_title.unknown_file"), Cow::Borrowed),
        Location::Remote(_) => Cow::Owned(crate::utils::paths::document_name(location)),
    }
}

/// Generate window title from the document being read
pub fn generate_window_title(content: &DocumentContent) -> String {
    match content {
        DocumentContent::File(path) => format!("Arto - {}", extract_filename(path)),
        DocumentContent::FileError(path, _) => {
            t!("app.window_title.error", name = extract_filename(path)).into_owned()
        }
        DocumentContent::None => "Arto".to_string(),
    }
}
