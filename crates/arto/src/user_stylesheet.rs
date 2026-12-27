//! The reader's own stylesheet, `custom.css` beside `config.json`: making
//! one and opening it. `assets` serves it and `config` watches it.

use std::io::{self, Write as _};
use std::path::Path;

/// What a stylesheet Arto makes starts with: examples, none of them in force.
const TEMPLATE: &str = include_str!("../assets/custom.css");

/// Write the commented template to `path` unless there is a file there.
pub fn create_if_missing(path: &Path) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    // `create_new` rather than a test for existence and a write: the file is
    // the reader's, and nothing may come between the two.
    match std::fs::File::create_new(path) {
        Ok(mut file) => file.write_all(TEMPLATE.as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Open the stylesheet in whatever edits CSS here, or show the folder it is
/// in when nothing answers for it.
///
/// Blocks until the launcher returns, so not for the UI thread.
pub fn open(path: &Path) {
    if let Err(error) = open::that(path) {
        tracing::warn!(%error, ?path, "Failed to open the custom stylesheet");
        crate::utils::file_operations::reveal_in_finder(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use indoc::indoc;

    /// `css` with its comments taken out.
    fn without_comments(css: &str) -> String {
        let mut rest = css;
        let mut kept = String::new();
        while let Some((before, after)) = rest.split_once("/*") {
            kept.push_str(before);
            rest = after.split_once("*/").expect("an unclosed comment").1;
        }
        kept + rest
    }

    #[test]
    fn the_template_changes_nothing() {
        assert_eq!(without_comments(TEMPLATE).trim(), "");
    }

    /// CSS comments do not nest: one opened inside another would end early
    /// and leave the rest of an example in force once uncommented.
    #[test]
    fn no_comment_in_the_template_holds_another() {
        for comment in TEMPLATE.split("/*").skip(1) {
            assert!(comment.contains("*/"), "{comment}");
        }
    }

    #[test]
    fn a_missing_stylesheet_is_created_from_the_template() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("arto").join("custom.css");

        create_if_missing(&path).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), TEMPLATE);
    }

    #[test]
    fn an_existing_stylesheet_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.css");
        let written = indoc! {"
            .markdown-body { color: red; }
        "};
        std::fs::write(&path, written).unwrap();

        create_if_missing(&path).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
    }
}
