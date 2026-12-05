//! The one document a window is reading.
//!
//! A window used to hold a list of documents and an index into it. Closing a
//! document lost nothing — the history remembers everything read — so the
//! list was a second place to look for what the history already knew, and it
//! stopped working the moment there were more than a dozen of them.
//!
//! What is left is the document on screen and the way it was reached:
//! [`Document`] is that, and the back-and-forward history inside it is
//! movement within the document's own links, not between open windows.
//!
//! | Module | Responsibility |
//! |--------|---------------|
//! | `access` | Reading and updating the document on screen |
//! | `changes` | What changed since the document was last read |
//! | `file_ops` | Opening a file, and the preferences window |
//! | `history` | Back, forward, and where the reader was on the page |

mod access;
mod changes;
mod file_ops;
mod history;

use crate::history::HistoryManager;
use arto_types::Location;
use rust_i18n::t;

/// What the window is showing.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DocumentContent {
    /// Nothing yet, so the welcome page is shown instead.
    #[default]
    None,
    /// A file from the filesystem.
    File(Location),
    /// A file that cannot be shown, and why.
    FileError(Location, Unreadable),
}

/// Why a file could not be shown, in the terms the reader can act on.
#[derive(Debug, Clone, PartialEq)]
pub enum Unreadable {
    /// Nothing is at the path any more: moved, renamed or deleted, often
    /// while it was open.
    Missing,
    /// The bytes are not UTF-8 text.
    NotText,
    /// Anything else, as the system worded it.
    Other(String),
    /// A mounted source could not give it, and why.
    Source(crate::mounts::Failure),
}

impl From<&std::io::Error> for Unreadable {
    fn from(error: &std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::Missing,
            std::io::ErrorKind::InvalidData => Self::NotText,
            _ => Self::Other(error.to_string()),
        }
    }
}

/// The document a window is reading, and how it got there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Document {
    pub content: DocumentContent,
    /// Back and forward within the document's own links.
    pub history: HistoryManager,
}

impl Document {
    pub fn new(location: impl Into<Location>) -> Self {
        let location = location.into();
        let mut history = HistoryManager::new();
        history.push(location.clone());
        Self {
            content: DocumentContent::File(location),
            history,
        }
    }

    /// Where the document being read is, if anything is shown.
    pub fn location(&self) -> Option<&Location> {
        match &self.content {
            DocumentContent::File(location) | DocumentContent::FileError(location, _) => {
                Some(location)
            }
            _ => None,
        }
    }

    /// Whether there is no document to show — the welcome page's condition.
    pub fn is_empty(&self) -> bool {
        matches!(
            self.content,
            DocumentContent::None | DocumentContent::FileError(_, _)
        )
    }

    /// The name to put in the header and the window title.
    pub fn display_name(&self) -> String {
        match &self.content {
            DocumentContent::File(location) | DocumentContent::FileError(location, _) => {
                location.name().unwrap_or_else(|| match location {
                    Location::Local(_) => t!("app.document.unnamed").into_owned(),
                    Location::Remote(_) => crate::utils::paths::document_name(location),
                })
            }
            DocumentContent::None => t!("app.document.welcome").into_owned(),
        }
    }

    /// Put a document that could not be shown back to being read, so the
    /// viewer asks for it again; whether anything changed.
    ///
    /// The error page holds no viewer, and a viewer is what reads.
    pub fn read_again(&mut self) -> bool {
        match &self.content {
            DocumentContent::FileError(location, _) => {
                self.content = DocumentContent::File(location.clone());
                true
            }
            DocumentContent::File(_) | DocumentContent::None => false,
        }
    }

    /// Follow a link to another document, remembering where it came from.
    pub fn navigate_to(&mut self, location: impl Into<Location>) {
        let location = location.into();
        self.history.push(location.clone());
        self.content = DocumentContent::File(location);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_fresh_window_holds_nothing() {
        let document = Document::default();
        assert_eq!(document.content, DocumentContent::None);
        assert!(document.is_empty());
        assert_eq!(document.location(), None);
        assert_eq!(document.display_name(), "Welcome");
    }

    #[test]
    fn a_file_is_its_own_first_history_entry() {
        let location = Location::from(PathBuf::from("/test/file.md"));
        let document = Document::new(location.clone());

        assert_eq!(document.content, DocumentContent::File(location.clone()));
        assert_eq!(document.location(), Some(&location));
        assert!(!document.is_empty());
        assert_eq!(document.history.current_location(), Some(&location));
    }

    #[test]
    fn why_a_file_cannot_be_shown_follows_the_kind_of_failure() {
        use std::io::{Error, ErrorKind};

        let missing = Error::from(ErrorKind::NotFound);
        assert_eq!(Unreadable::from(&missing), Unreadable::Missing);

        // What `read_to_string` reports for bytes that are not UTF-8.
        let not_text = Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8");
        assert_eq!(Unreadable::from(&not_text), Unreadable::NotText);

        let denied = Error::new(ErrorKind::PermissionDenied, "Permission denied");
        assert_eq!(
            Unreadable::from(&denied),
            Unreadable::Other("Permission denied".to_string())
        );
    }

    #[test]
    fn a_document_that_could_not_be_read_is_read_again_when_asked() {
        let mounted = Location::Remote(arto_types::RemoteLocation::new("wiki", "faq"));
        for location in [Location::from(PathBuf::from("/gone.md")), mounted] {
            let mut document = Document {
                content: DocumentContent::FileError(
                    location.clone(),
                    Unreadable::Other("sign in first".into()),
                ),
                ..Default::default()
            };

            assert!(document.read_again());
            assert_eq!(document.content, DocumentContent::File(location));
        }
    }

    #[test]
    fn a_document_on_screen_or_none_is_left_as_it_is_by_reading_again() {
        let shown = Document::new(Path::new("/a.md"));
        for document in [shown, Document::default()] {
            let mut again = document.clone();

            assert!(!again.read_again());
            assert_eq!(again, document);
        }
    }

    #[test]
    fn a_file_that_cannot_be_shown_is_still_a_file() {
        let location = Location::from(PathBuf::from("/path/to/binary.exe"));
        let document = Document {
            content: DocumentContent::FileError(location.clone(), Unreadable::NotText),
            ..Default::default()
        };
        assert!(document.is_empty());
        assert_eq!(document.location(), Some(&location));
        assert_eq!(document.display_name(), "binary.exe");
    }

    #[test]
    fn the_name_is_the_file_name_whatever_is_in_it() {
        assert_eq!(
            Document::new(Path::new("/path/to/README")).display_name(),
            "README"
        );
        assert_eq!(
            Document::new(Path::new("/path/to/日本語ファイル.md")).display_name(),
            "日本語ファイル.md"
        );
        assert_eq!(
            Document::new(Path::new("/path/to/notes_📝.md")).display_name(),
            "notes_📝.md"
        );
        assert_eq!(
            Document::new(Path::new("/path/to/.hidden.md")).display_name(),
            ".hidden.md"
        );
    }

    #[test]
    fn a_path_with_no_name_is_unnamed() {
        let document = Document {
            content: DocumentContent::File(PathBuf::from("/").into()),
            ..Default::default()
        };
        assert_eq!(document.display_name(), "Unnamed");
    }

    #[test]
    fn following_a_link_records_where_it_came_from() {
        let mut document = Document::new(Path::new("/test/first.md"));
        document.navigate_to(Path::new("/test/second.md"));

        assert_eq!(
            document.content,
            DocumentContent::File(PathBuf::from("/test/second.md").into())
        );
        assert!(document.history.can_go_back());
    }
}
