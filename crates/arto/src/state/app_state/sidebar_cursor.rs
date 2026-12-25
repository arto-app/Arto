//! Pure functions for sidebar cursor navigation.
//!
//! These functions compute cursor movement within a flat list of visible items,
//! enabling j/k style keyboard navigation in the sidebar file tree.
//! No Dioxus dependency — easy to unit test.

use std::collections::HashSet;

use super::sidebar::{Group, PanelRow, TreeRow};
use crate::sources::{Item, Listing};
use arto_types::Location;

/// Maximum recursion depth for directory traversal.
/// Prevents unbounded recursion from symlink cycles or extremely deep trees.
const MAX_DEPTH: usize = 128;

/// Whether the tree draws `item`: everything when every file is shown, and
/// otherwise containers and the documents it renders. The tree and the
/// cursor ask the same question, so the cursor walks the rows the eye sees.
pub fn shown_in_tree(item: &Item, show_all_files: bool) -> bool {
    show_all_files || item.kind.is_container() || item.markdown
}

/// Build a flat list of visible tree nodes, over every root the tree shows.
///
/// Walks the same listings `file_explorer.rs` draws: each root heads its own
/// subtree, in the order its source lists it, so the cursor moves down
/// through one root and on into the next exactly as the eye does. Respects
/// `show_all_files` (hides non-markdown files when false) and only recurses
/// into expanded directories.
pub fn visible_items_in_roots(
    roots: &[(Group, Location)],
    expanded: &HashSet<TreeRow>,
    show_all_files: bool,
) -> Vec<PanelRow> {
    let mut items = Vec::new();
    for (group, root) in roots {
        items.push((*group, root.clone()));
        // A shut root is one row, not a subtree. The rows under it are not
        // drawn, and a cursor that walked them would disappear into a folder
        // nobody had opened.
        let key = (*group, root.clone(), root.clone());
        if expanded.contains(&key) {
            Walk {
                group: *group,
                root,
                expanded,
                show_all_files,
                list: &crate::sources::listing,
            }
            .collect(root, &mut items, 0);
        }
    }
    items
}

/// One root's tree, walked down its open rows.
struct Walk<'a> {
    group: Group,
    root: &'a Location,
    expanded: &'a HashSet<TreeRow>,
    show_all_files: bool,
    list: &'a dyn Fn(&Location) -> Listing,
}

impl Walk<'_> {
    fn collect(&self, at: &Location, out: &mut Vec<PanelRow>, depth: usize) {
        if depth >= MAX_DEPTH {
            tracing::warn!(%at, depth, "Reached max recursion depth in sidebar cursor");
            return;
        }
        for item in (self.list)(at).items() {
            if !shown_in_tree(item, self.show_all_files) {
                continue;
            }
            out.push((self.group, item.location.clone()));

            // Recurse into expanded directories. The row is the root it
            // descends from as well as where it is: one folder can be drawn
            // under two roots, open in one and shut in the other.
            let key = (self.group, self.root.clone(), item.location.clone());
            if item.kind.is_container() && self.expanded.contains(&key) {
                self.collect(&item.location, out, depth + 1);
            }
        }
    }
}

/// Move cursor down (next item). Returns the new cursor position.
///
/// - `None` current → first item
/// - At end → stays at last item (no wrap)
/// - Current not found in items → first item
pub fn move_down<T: Clone + PartialEq>(current: &Option<T>, items: &[T]) -> Option<T> {
    if items.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return Some(items[0].clone());
    };
    let pos = items.iter().position(|item| item == cur);
    match pos {
        Some(i) if i + 1 < items.len() => Some(items[i + 1].clone()),
        Some(i) => Some(items[i].clone()), // stay at end
        None => Some(items[0].clone()),    // current not found
    }
}

/// Move cursor up (previous item). Returns the new cursor position.
///
/// - `None` current → last item
/// - At start → stays at first item (no wrap)
/// - Current not found in items → last item
pub fn move_up<T: Clone + PartialEq>(current: &Option<T>, items: &[T]) -> Option<T> {
    if items.is_empty() {
        return None;
    }
    let Some(cur) = current else {
        return Some(items[items.len() - 1].clone());
    };
    let pos = items.iter().position(|item| item == cur);
    match pos {
        Some(0) => Some(items[0].clone()), // stay at start
        Some(i) => Some(items[i - 1].clone()),
        None => Some(items[items.len() - 1].clone()), // current not found
    }
}

/// Find the parent directory entry in the visible list.
///
/// Used for the "collapse" action: when cursor is on a file or collapsed directory,
/// move cursor to its parent directory in the tree.
pub fn find_parent_dir(current: &PanelRow, items: &[PanelRow]) -> Option<PanelRow> {
    let (group, location) = current;
    let parent = crate::sources::parent(location)?;
    items
        .iter()
        .find(|(row_group, row)| row_group == group && *row == parent)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::ItemKind;
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    /// One root's visible items, without the root row `visible_items_in_roots`
    /// draws above them.
    fn visible_items(
        root: &Path,
        expanded: &HashSet<TreeRow>,
        show_all_files: bool,
    ) -> Vec<PathBuf> {
        rows(root, expanded, show_all_files)
            .into_iter()
            .filter_map(|(_, location)| {
                crate::sources::local_path(&location).map(Path::to_path_buf)
            })
            .collect()
    }

    /// The rows themselves, for the tests that care which list they are in.
    fn rows(root: &Path, expanded: &HashSet<TreeRow>, show_all_files: bool) -> Vec<PanelRow> {
        let mut items = Vec::new();
        let root = Location::from(root);
        Walk {
            group: Group::Current,
            root: &root,
            expanded,
            show_all_files,
            list: &crate::sources::listing,
        }
        .collect(&root, &mut items, 0);
        items
    }

    fn item(path: &str, kind: ItemKind, markdown: bool) -> Item {
        Item {
            location: Location::from(Path::new(path)),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            kind,
            markdown,
        }
    }

    #[test]
    fn the_tree_draws_folders_and_markdown_and_everything_when_asked() {
        let folder = item("/w/docs", ItemKind::Container, false);
        let markdown = item("/w/a.md", ItemKind::Document, true);
        let text = item("/w/a.txt", ItemKind::Document, false);

        assert!(shown_in_tree(&folder, false));
        assert!(shown_in_tree(&markdown, false));
        assert!(!shown_in_tree(&text, false));
        assert!(shown_in_tree(&text, true));
    }

    #[test]
    fn the_cursor_walks_whatever_the_source_lists_in_its_order() {
        let expanded: HashSet<TreeRow> = [(
            Group::Current,
            Location::from(Path::new("/w")),
            Location::from(Path::new("/w/docs")),
        )]
        .into();
        let list = |at: &Location| match at.to_string().as_str() {
            "/w" => Listing::Ready(vec![
                item("/w/docs", ItemKind::Container, false),
                item("/w/z.md", ItemKind::Document, true),
                item("/w/a.txt", ItemKind::Document, false),
            ]),
            "/w/docs" => Listing::Ready(vec![item("/w/docs/guide.md", ItemKind::Document, true)]),
            _ => Listing::Failed("nothing there".into()),
        };
        let root = Location::from(Path::new("/w"));
        let mut rows = Vec::new();

        Walk {
            group: Group::Current,
            root: &root,
            expanded: &expanded,
            show_all_files: false,
            list: &list,
        }
        .collect(&root, &mut rows, 0);

        assert_eq!(
            rows.into_iter()
                .map(|(_, at)| at.to_string())
                .collect::<Vec<_>>(),
            ["/w/docs", "/w/docs/guide.md", "/w/z.md"]
        );
    }

    /// A source that answers a listing a moment after it is asked, as one
    /// behind a driver does: `Loading` until it has, then the entries.
    struct Slow {
        answered: std::cell::Cell<bool>,
    }

    impl Slow {
        fn listing(&self, at: &Location) -> Listing {
            match (at.to_string().as_str(), self.answered.get()) {
                ("/w", _) => Listing::Ready(vec![item("/w/wiki", ItemKind::Both, true)]),
                ("/w/wiki", false) => Listing::Loading,
                ("/w/wiki", true) => {
                    Listing::Ready(vec![item("/w/wiki/page", ItemKind::Document, true)])
                }
                _ => Listing::Failed("run `wiki login` first".into()),
            }
        }
    }

    #[test]
    fn rows_a_source_has_not_listed_yet_appear_once_it_has() {
        let source = Slow {
            answered: std::cell::Cell::new(false),
        };
        let root = Location::from(Path::new("/w"));
        let expanded: HashSet<TreeRow> = [(
            Group::Current,
            root.clone(),
            Location::from(Path::new("/w/wiki")),
        )]
        .into();
        let walk = |source: &Slow| {
            let mut rows = Vec::new();
            Walk {
                group: Group::Current,
                root: &root,
                expanded: &expanded,
                show_all_files: false,
                list: &|at| source.listing(at),
            }
            .collect(&root, &mut rows, 0);
            rows.into_iter()
                .map(|(_, at)| at.to_string())
                .collect::<Vec<_>>()
        };

        assert_eq!(walk(&source), ["/w/wiki"]);
        source.answered.set(true);
        assert_eq!(walk(&source), ["/w/wiki", "/w/wiki/page"]);
    }

    fn setup_test_tree() -> TempDir {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // Create structure:
        // root/
        //   alpha/
        //     nested.md
        //   beta/
        //   file_a.md
        //   file_b.txt
        //   file_c.markdown
        fs::create_dir(root.join("alpha")).unwrap();
        fs::write(root.join("alpha/nested.md"), "# Nested").unwrap();
        fs::create_dir(root.join("beta")).unwrap();
        fs::write(root.join("file_a.md"), "# A").unwrap();
        fs::write(root.join("file_b.txt"), "text").unwrap();
        fs::write(root.join("file_c.markdown"), "# C").unwrap();

        tmp
    }

    #[test]
    fn visible_items_no_expanded_markdown_only() {
        let tmp = setup_test_tree();
        let root = tmp.path();
        let expanded = HashSet::new();

        let items = visible_items(root, &expanded, false);

        // Dirs first (alpha, beta), then markdown files (file_a.md, file_c.markdown)
        // file_b.txt is hidden (not markdown)
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].file_name().unwrap(), "alpha");
        assert_eq!(items[1].file_name().unwrap(), "beta");
        assert_eq!(items[2].file_name().unwrap(), "file_a.md");
        assert_eq!(items[3].file_name().unwrap(), "file_c.markdown");
    }

    #[test]
    fn visible_items_show_all_files() {
        let tmp = setup_test_tree();
        let root = tmp.path();
        let expanded = HashSet::new();

        let items = visible_items(root, &expanded, true);

        // Dirs first, then all files including .txt
        assert_eq!(items.len(), 5);
        assert_eq!(items[2].file_name().unwrap(), "file_a.md");
        assert_eq!(items[3].file_name().unwrap(), "file_b.txt");
        assert_eq!(items[4].file_name().unwrap(), "file_c.markdown");
    }

    #[test]
    fn a_shut_root_is_one_row() {
        let tmp = setup_test_tree();
        let root = tmp.path();

        let items = visible_items_in_roots(
            &[(Group::Current, Location::from(root))],
            &HashSet::new(),
            false,
        );

        assert_eq!(items, vec![(Group::Current, Location::from(root))]);
    }

    #[test]
    fn an_open_root_is_its_rows_as_well() {
        let tmp = setup_test_tree();
        let root = tmp.path();
        let mut expanded = HashSet::new();
        expanded.insert((Group::Current, Location::from(root), Location::from(root)));

        let items =
            visible_items_in_roots(&[(Group::Current, Location::from(root))], &expanded, false);

        assert!(items.len() > 1);
        assert_eq!(items[0], (Group::Current, Location::from(root)));
    }

    #[test]
    fn visible_items_with_expanded_dir() {
        let tmp = setup_test_tree();
        let root = tmp.path();
        let mut expanded = HashSet::new();
        expanded.insert((
            Group::Current,
            Location::from(root),
            Location::from(root.join("alpha")),
        ));

        let items = visible_items(root, &expanded, false);

        // alpha, alpha/nested.md, beta, file_a.md, file_c.markdown
        assert_eq!(items.len(), 5);
        assert_eq!(items[0].file_name().unwrap(), "alpha");
        assert_eq!(items[1].file_name().unwrap(), "nested.md");
        assert_eq!(items[2].file_name().unwrap(), "beta");
    }

    #[test]
    fn visible_items_empty_dir() {
        let tmp = TempDir::new().unwrap();
        let expanded = HashSet::new();

        let items = visible_items(tmp.path(), &expanded, true);
        assert!(items.is_empty());
    }

    /// The history draws a document once under every day it was read on, so
    /// two rows can name one path. The day is part of what names a row, and
    /// this is why: keyed by the path alone the cursor found the first of them
    /// wherever it stood, and everything below the second was unreachable.
    #[test]
    fn the_cursor_walks_past_a_document_listed_under_two_days() {
        use crate::state::Group;
        use crate::visits::Bucket;

        let items = vec![
            (
                Group::Day(Bucket::Today),
                Location::from(Path::new("/a.md")),
            ),
            (
                Group::Day(Bucket::Today),
                Location::from(Path::new("/b.md")),
            ),
            (
                Group::Day(Bucket::Yesterday),
                Location::from(Path::new("/a.md")),
            ),
            (
                Group::Day(Bucket::Yesterday),
                Location::from(Path::new("/c.md")),
            ),
        ];

        let mut at = Some(items[0].clone());
        for expected in &items[1..] {
            at = move_down(&at, &items);
            assert_eq!(at.as_ref(), Some(expected));
        }

        for expected in items[..items.len() - 1].iter().rev() {
            at = move_up(&at, &items);
            assert_eq!(at.as_ref(), Some(expected));
        }
    }

    #[test]
    fn move_down_from_none_selects_first() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        assert_eq!(move_down(&None, &items), Some(PathBuf::from("/a")));
    }

    #[test]
    fn move_down_advances() {
        let items = vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        let current = Some(PathBuf::from("/a"));
        assert_eq!(move_down(&current, &items), Some(PathBuf::from("/b")));
    }

    #[test]
    fn move_down_stays_at_end() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        let current = Some(PathBuf::from("/b"));
        assert_eq!(move_down(&current, &items), Some(PathBuf::from("/b")));
    }

    #[test]
    fn move_down_current_not_found_selects_first() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        let current = Some(PathBuf::from("/missing"));
        assert_eq!(move_down(&current, &items), Some(PathBuf::from("/a")));
    }

    #[test]
    fn move_down_empty_list() {
        assert_eq!(move_down::<PathBuf>(&None, &[]), None);
        assert_eq!(move_down(&Some(PathBuf::from("/a")), &[]), None);
    }

    #[test]
    fn move_up_from_none_selects_last() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        assert_eq!(move_up(&None, &items), Some(PathBuf::from("/b")));
    }

    #[test]
    fn move_up_advances() {
        let items = vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        let current = Some(PathBuf::from("/c"));
        assert_eq!(move_up(&current, &items), Some(PathBuf::from("/b")));
    }

    #[test]
    fn move_up_stays_at_start() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        let current = Some(PathBuf::from("/a"));
        assert_eq!(move_up(&current, &items), Some(PathBuf::from("/a")));
    }

    #[test]
    fn move_up_current_not_found_selects_last() {
        let items = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        let current = Some(PathBuf::from("/missing"));
        assert_eq!(move_up(&current, &items), Some(PathBuf::from("/b")));
    }

    #[test]
    fn move_up_empty_list() {
        assert_eq!(move_up::<PathBuf>(&None, &[]), None);
    }

    #[test]
    fn move_single_item() {
        let items = vec![PathBuf::from("/only")];
        assert_eq!(move_down(&None, &items), Some(PathBuf::from("/only")));
        assert_eq!(move_up(&None, &items), Some(PathBuf::from("/only")));
        let current = Some(PathBuf::from("/only"));
        assert_eq!(move_down(&current, &items), Some(PathBuf::from("/only")));
        assert_eq!(move_up(&current, &items), Some(PathBuf::from("/only")));
    }

    /// A row, in the group the tree's own rows are in.
    fn row(path: &str) -> PanelRow {
        (Group::Current, Location::from(Path::new(path)))
    }

    #[test]
    fn find_parent_dir_found() {
        let items = vec![
            row("/root/alpha"),
            row("/root/alpha/file.md"),
            row("/root/beta"),
        ];

        assert_eq!(
            find_parent_dir(&row("/root/alpha/file.md"), &items),
            Some(row("/root/alpha"))
        );
    }

    #[test]
    fn find_parent_dir_not_in_list() {
        let items = vec![row("/root/alpha/file.md")];
        // Parent /root/alpha is not in items
        assert_eq!(find_parent_dir(&row("/root/alpha/file.md"), &items), None);
    }

    #[test]
    fn find_parent_dir_root_path() {
        let items = vec![row("/")];
        // Root has no parent
        assert_eq!(find_parent_dir(&row("/"), &items), None);
    }

    #[test]
    fn find_parent_dir_stays_in_its_own_group() {
        // The same folder is drawn in both groups; going up from a row in one
        // of them must not land in the other.
        let items = vec![
            (Group::Current, Location::from(Path::new("/w/arto"))),
            (Group::Current, Location::from(Path::new("/w/arto/docs"))),
            (Group::Bookmark, Location::from(Path::new("/w/arto"))),
        ];

        assert_eq!(
            find_parent_dir(
                &(Group::Current, Location::from(Path::new("/w/arto/docs"))),
                &items
            ),
            Some((Group::Current, Location::from(Path::new("/w/arto"))))
        );
        assert_eq!(
            find_parent_dir(
                &(Group::Bookmark, Location::from(Path::new("/w/arto/docs"))),
                &items
            ),
            Some((Group::Bookmark, Location::from(Path::new("/w/arto"))))
        );
        // …and the group with no such parent drawn in it has nowhere to go.
        assert_eq!(
            find_parent_dir(
                &(Group::Flat, Location::from(Path::new("/w/arto/docs"))),
                &items
            ),
            None
        );
    }
}
