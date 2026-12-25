//! What the reader kept: one list, read as two.
//!
//! A bookmarked *folder* is one of the tree's places — the Files face heads a
//! tree with it — and a bookmarked *file* is a starred document, which the
//! Starred face lists. Nothing is in both, so keeping them apart on disk would
//! buy nothing and cost a second list to keep in step; the two faces are the
//! two halves of this one, told apart by what the location points at.
//!
//! Every location that goes in is repaired to the spelling its own folders use
//! ([`crate::sources::true_location`]), because everything asked of this
//! list — is it bookmarked, remove it, move it beside that one — compares
//! paths, and a caller that spelled one differently gets "no" to all of them.
//!
//! [`BOOKMARKS`] announces every change; every window listens, because the
//! list is the app's, not a window's.

use crate::sources::{true_location, ItemKind};
use crate::utils::data_store::{app_data_file, JsonFile, Shared};
use arto_types::Location;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::LazyLock;

/// A single bookmark: a file starred, or a folder kept as a place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    /// The bookmarked document or directory
    #[serde(rename = "path")]
    pub location: Location,
    /// Custom display name (if None, use file/directory name)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Bookmark {
    /// Create a new bookmark of the given location.
    ///
    /// Spelled by its own folders. Everything that answers a question about
    /// this list — is it bookmarked, remove it, move it beside that one —
    /// compares paths, and a caller that spelled one differently from the
    /// stored entry gets "no" to every one of those questions. Only what goes
    /// in is repaired: what comes back out is then already right, so nothing
    /// on a render path has to touch the filesystem.
    pub fn new(location: impl Into<Location>) -> Self {
        Self {
            location: true_location(&location.into()),
            name: None,
        }
    }

    /// Whether this bookmark is one of the places: a folder on this disk,
    /// which the tree can be rooted at.
    pub fn is_place(&self) -> bool {
        self.shelf() == Shelf::Places
    }

    /// Whether this bookmark is one of the starred documents.
    pub fn is_starred_document(&self) -> bool {
        self.shelf() == Shelf::Starred
    }

    fn shelf(&self) -> Shelf {
        shelf(
            crate::sources::kind(&self.location),
            crate::sources::local_path(&self.location).is_some(),
        )
    }

    /// Check if the bookmarked document or directory exists
    pub fn exists(&self) -> bool {
        crate::sources::kind(&self.location).is_some()
    }
}

/// Which list a bookmark is shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shelf {
    Places,
    Starred,
    /// A container that is no folder here and cannot be read: nowhere.
    Neither,
}

/// The list a bookmark of `kind` belongs in: a folder on this disk is a
/// place; anything that can be read — a page with pages under it too — is
/// a starred document; one that has gone is still a starred row, drawn as
/// missing, so it can be taken off.
fn shelf(kind: Option<ItemKind>, local: bool) -> Shelf {
    match kind {
        Some(ItemKind::Container) if local => Shelf::Places,
        Some(ItemKind::Container) => Shelf::Neither,
        Some(ItemKind::Document | ItemKind::Both) | None => Shelf::Starred,
    }
}

/// Bookmarks storage (saved to bookmarks.json)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Bookmarks {
    /// List of bookmarked paths
    pub items: Vec<Bookmark>,
}

impl Bookmarks {
    /// The bookmarked directories, in the order they were arranged.
    ///
    /// These are the tree's permanent roots. Bookmarking a folder and giving
    /// the tree a place to start are the same act, so they are the same list
    /// rather than two that have to be kept in step.
    ///
    /// Unused until the tree grows more than one root.
    #[allow(dead_code)]
    pub fn places(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter(|bookmark| bookmark.is_place())
            .filter_map(|bookmark| crate::sources::local_path(&bookmark.location).map(Into::into))
            .collect()
    }

    /// One entry per path, however the file spells them.
    ///
    /// A file written before the spellings were repaired holds paths as they
    /// were typed. Left alone they would name the same folders as the tree
    /// does without being equal to them, so nothing done to a row would find
    /// the entry behind it — and a folder listed twice under two spellings
    /// would be drawn twice.
    fn folded(self) -> Self {
        let mut seen = std::collections::HashSet::new();
        Self {
            items: self
                .items
                .into_iter()
                .map(|item| Bookmark {
                    location: true_location(&item.location),
                    ..item
                })
                .filter(|item| seen.insert(item.location.clone()))
                .collect(),
        }
    }

    /// Remove a bookmark by location
    pub fn remove(&mut self, location: &Location) {
        self.items.retain(|b| b.location != *location);
    }

    /// Toggle bookmark (add if not present, remove if present)
    ///
    /// Returns `true` if the location is now bookmarked, `false` if removed.
    pub fn toggle(&mut self, location: impl Into<Location>) -> bool {
        let location = true_location(&location.into());
        if self.contains(&location) {
            self.remove(&location);
            false
        } else {
            self.items.push(Bookmark::new(location));
            true
        }
    }

    /// Put `new` where `old` was.
    ///
    /// The position is the point: the places are in an order somebody
    /// arranged, and a bookmark that moved up a folder is still the same
    /// entry on that list. A `new` already on the list absorbs `old` rather
    /// than appearing twice.
    ///
    /// Returns `true` if `old` was there to replace.
    pub fn replace(&mut self, old: &Location, new: impl Into<Location>) -> bool {
        let new = new.into();
        let Some(index) = self.items.iter().position(|item| item.location == *old) else {
            return false;
        };
        if self.contains(&new) {
            self.items.remove(index);
        } else {
            self.items[index] = Bookmark::new(new);
        }
        true
    }

    /// Check if a location is already bookmarked
    pub fn contains(&self, location: &Location) -> bool {
        self.items.iter().any(|b| b.location == *location)
    }

    /// Move one bookmark to just before or just after another.
    ///
    /// Named by location rather than by position, because the list is drawn in
    /// more than one place and never all of it: the tree's places are the
    /// directories out of this list, so a row's position on screen is not its
    /// position here.
    ///
    /// Which side is the caller's to decide, and it is what makes every
    /// position reachable — landing only ever *before* a row leaves no way to
    /// say "last".
    ///
    /// Returns `true` if the list changed.
    pub fn move_to(&mut self, moved: &Location, target: &Location, after: bool) -> bool {
        if moved == target {
            return false;
        }
        let Some(from) = self.items.iter().position(|item| item.location == *moved) else {
            return false;
        };
        let item = self.items.remove(from);
        match self.items.iter().position(|item| item.location == *target) {
            Some(at) => self.items.insert(at + usize::from(after), item),
            None => {
                self.items.insert(from, item);
                return false;
            }
        }
        true
    }

    // Test-only methods
    #[cfg(test)]
    pub fn add(&mut self, location: impl Into<Location>) {
        let location = location.into();
        if !self.contains(&location) {
            self.items.push(Bookmark::new(location));
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

/// The bookmarks, shared by every window and announced when they change.
///
/// Every window subscribes, because the list is the app's, not a window's.
pub static BOOKMARKS: LazyLock<Shared<Bookmarks>> = LazyLock::new(|| {
    let file = JsonFile::<Bookmarks>::at(app_data_file("bookmarks.json"));
    let bookmarks = file.load_or_default().folded();
    Shared::new(file, bookmarks)
});

/// Toggle a bookmark and broadcast the change.
///
/// Returns `true` if the location is now bookmarked, `false` if removed.
pub fn toggle_bookmark(location: impl Into<Location>) -> bool {
    let location = location.into();
    BOOKMARKS.update(|bookmarks| (bookmarks.toggle(location), true))
}

/// Replace a bookmark with another location and broadcast the change.
pub fn replace_bookmark(old: &Location, new: impl Into<Location>) -> bool {
    let new = new.into();
    BOOKMARKS.update(|bookmarks| {
        let replaced = bookmarks.replace(old, new);
        (replaced, replaced)
    })
}

/// Move a bookmark beside another and broadcast the change.
///
/// Returns `true` if the list changed.
pub fn move_bookmark(moved: &Location, target: &Location, after: bool) -> bool {
    BOOKMARKS.update(|bookmarks| {
        let moved = bookmarks.move_to(moved, target, after);
        (moved, moved)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tempfile::TempDir;

    fn local(path: &str) -> Location {
        Location::from(Path::new(path))
    }

    /// The list as written down. `places()` reads the filesystem to tell a
    /// folder from a file, which these paths are neither of.
    fn paths(bookmarks: &Bookmarks) -> Vec<String> {
        bookmarks
            .items
            .iter()
            .map(|item| item.location.to_string())
            .collect()
    }

    // The spelling is repaired against the disk, which only answers on the
    // platforms whose filesystem is case-insensitive. Elsewhere the two names
    // are two directories and there is nothing to fold.
    #[cfg(target_os = "macos")]
    #[test]
    fn loading_folds_two_spellings_of_one_path_into_one_entry() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Notes")).unwrap();

        let loaded = Bookmarks {
            items: vec![
                Bookmark::new(dir.path().join("Notes")),
                Bookmark::new(local("/elsewhere")),
                Bookmark::new(dir.path().join("notes")),
            ],
        }
        .folded();

        assert_eq!(
            paths(&loaded),
            vec![
                dir.path().join("Notes").to_string_lossy().to_string(),
                "/elsewhere".to_string(),
            ]
        );
    }

    #[test]
    fn moving_a_bookmark_after_another_puts_it_there() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));
        bookmarks.add(local("/b"));
        bookmarks.add(local("/c"));

        assert!(bookmarks.move_to(&local("/a"), &local("/c"), true));

        assert_eq!(paths(&bookmarks), vec!["/b", "/c", "/a"]);
    }

    #[test]
    fn moving_a_bookmark_before_another_puts_it_there() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));
        bookmarks.add(local("/b"));
        bookmarks.add(local("/c"));

        assert!(bookmarks.move_to(&local("/c"), &local("/a"), false));

        assert_eq!(paths(&bookmarks), vec!["/c", "/a", "/b"]);
    }

    #[test]
    fn moving_a_bookmark_past_entries_the_list_is_drawn_without() {
        // The tree's places are the directories out of this list, so the row
        // above one of them on screen need not be the entry above it here.
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/dir-a"));
        bookmarks.add(local("/note.md"));
        bookmarks.add(local("/dir-b"));

        assert!(bookmarks.move_to(&local("/dir-b"), &local("/dir-a"), false));

        assert_eq!(paths(&bookmarks), vec!["/dir-b", "/dir-a", "/note.md"]);
    }

    #[test]
    fn moving_a_bookmark_onto_itself_changes_nothing() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));
        bookmarks.add(local("/b"));

        assert!(!bookmarks.move_to(&local("/a"), &local("/a"), true));
        assert_eq!(paths(&bookmarks), vec!["/a", "/b"]);
    }

    #[test]
    fn moving_a_bookmark_that_is_not_there_leaves_the_list_alone() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));
        bookmarks.add(local("/b"));

        assert!(!bookmarks.move_to(&local("/a"), &local("/gone"), true));
        assert_eq!(paths(&bookmarks), vec!["/a", "/b"]);
    }

    #[test]
    fn replacing_a_place_keeps_its_position() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));
        bookmarks.add(local("/w/arto/docs"));
        bookmarks.add(local("/b"));

        assert!(bookmarks.replace(&local("/w/arto/docs"), local("/w/arto")));

        assert_eq!(paths(&bookmarks), vec!["/a", "/w/arto", "/b"]);
    }

    #[test]
    fn replacing_a_place_with_one_already_listed_only_removes_it() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/w/arto"));
        bookmarks.add(local("/w/arto/docs"));

        assert!(bookmarks.replace(&local("/w/arto/docs"), local("/w/arto")));

        assert_eq!(paths(&bookmarks), vec!["/w/arto"]);
    }

    #[test]
    fn replacing_a_place_that_is_not_there_changes_nothing() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/a"));

        assert!(!bookmarks.replace(&local("/b"), local("/c")));
        assert_eq!(paths(&bookmarks), vec!["/a"]);
    }

    #[test]
    fn a_folder_here_is_a_place_and_anything_readable_is_starred() {
        assert_eq!(shelf(Some(ItemKind::Container), true), Shelf::Places);
        assert_eq!(shelf(Some(ItemKind::Document), true), Shelf::Starred);
        assert_eq!(shelf(Some(ItemKind::Both), false), Shelf::Starred);
        assert_eq!(shelf(Some(ItemKind::Container), false), Shelf::Neither);
        assert_eq!(shelf(None, true), Shelf::Starred);
    }

    #[test]
    fn test_bookmark_exists() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.md");
        std::fs::write(&file_path, "test").unwrap();

        let existing = Bookmark::new(&file_path);
        assert!(existing.exists());

        let non_existing = Bookmark::new(local("/non/existent/path.md"));
        assert!(!non_existing.exists());
    }

    #[test]
    fn test_bookmarks_add_remove() {
        let mut bookmarks = Bookmarks::default();

        bookmarks.add(local("/path/to/file1.md"));
        assert_eq!(bookmarks.len(), 1);
        assert!(bookmarks.contains(&local("/path/to/file1.md")));

        // Adding same path again should not duplicate
        bookmarks.add(local("/path/to/file1.md"));
        assert_eq!(bookmarks.len(), 1);

        bookmarks.add(local("/path/to/file2.md"));
        assert_eq!(bookmarks.len(), 2);

        bookmarks.remove(&local("/path/to/file1.md"));
        assert_eq!(bookmarks.len(), 1);
        assert!(!bookmarks.contains(&local("/path/to/file1.md")));
    }

    #[test]
    fn test_bookmarks_toggle() {
        let mut bookmarks = Bookmarks::default();

        // Toggle on
        let result = bookmarks.toggle(local("/path/to/file.md"));
        assert!(result);
        assert!(bookmarks.contains(&local("/path/to/file.md")));

        // Toggle off
        let result = bookmarks.toggle(local("/path/to/file.md"));
        assert!(!result);
        assert!(!bookmarks.contains(&local("/path/to/file.md")));
    }

    #[test]
    fn test_bookmarks_serialization() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.add(local("/path/to/file.md"));
        bookmarks.items[0].name = Some("My File".to_string());

        let json = serde_json::to_string_pretty(&bookmarks).unwrap();
        let parsed: Bookmarks = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.items[0].location, local("/path/to/file.md"));
        assert_eq!(parsed.items[0].name, Some("My File".to_string()));
    }

    #[test]
    fn a_bookmark_written_as_a_path_reads_back_as_a_file_and_is_written_the_same_way() {
        let json = r#"{"items":[{"path":"/path/to/file.md","name":"My File"}]}"#;
        let bookmarks: Bookmarks = serde_json::from_str(json).unwrap();

        assert_eq!(bookmarks.items[0].location, local("/path/to/file.md"));
        assert_eq!(serde_json::to_string(&bookmarks).unwrap(), json);
    }
}
