//! The disk, as a source: files and folders on this machine, answered in
//! Arto's own process.

use super::{
    Capabilities, Fetched, Item, ItemKind, Listing, Pending, RenderBase, Revision, Source,
    SourceError, Subscription, Text,
};
use crate::fuzzy::{best, Query};
use crate::state::Unreadable;
use crate::utils::file::is_markdown_file;
use crate::utils::paths::canonical_key;
use crate::watcher::{WatcherError, FILE_WATCHER};
use arto_types::Location;
use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use tokio::sync::broadcast;

/// The disk, as the source of every file on this machine.
pub struct Disk;

/// The path a file's location names. Every location the disk is asked
/// about is one of its own (see [`super::source_of`]).
fn path_of(location: &Location) -> &Path {
    match location {
        Location::Local(path) => path,
        // Never asked of the disk; a path that names nothing answers it.
        Location::Remote(_) => Path::new(""),
    }
}

impl Source for Disk {
    fn capabilities(&self, _: &Location) -> Capabilities {
        CAPABILITIES
    }

    fn local_path<'a>(&self, location: &'a Location) -> Option<&'a Path> {
        Some(path_of(location))
    }

    fn url(&self, _: &Location) -> Option<String> {
        None
    }

    fn kind(&self, location: &Location) -> Option<ItemKind> {
        kind(path_of(location))
    }

    fn name(&self, location: &Location) -> Option<String> {
        name(path_of(location))
    }

    fn parent(&self, location: &Location) -> Option<Location> {
        path_of(location).parent().map(Location::from)
    }

    // A folder is matched however it is spelled, and named as it is.
    fn trail(&self, root: &Location, location: &Location) -> Option<Vec<String>> {
        let root = match root {
            Location::Local(root) => root,
            Location::Remote(_) => return None,
        };
        let parent = path_of(location).parent()?;
        let below = canonical_key(parent)
            .strip_prefix(canonical_key(root))
            .ok()?
            .components()
            .count();
        let mut names = vec![name(root).unwrap_or_else(|| root.to_string_lossy().into_owned())];
        let mut folders: Vec<String> = parent
            .components()
            .rev()
            .take(below)
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        folders.reverse();
        names.extend(folders);
        Some(names)
    }

    fn true_location(&self, location: &Location) -> Location {
        Location::Local(crate::utils::paths::true_spelling(path_of(location)))
    }

    fn canonical(&self, location: &Location) -> Location {
        let path = path_of(location);
        Location::Local(path.canonicalize().unwrap_or_else(|_| path.to_path_buf()))
    }

    fn listing(&self, location: &Location) -> Listing {
        listing(path_of(location))
    }

    fn read<'a>(&'a self, location: &'a Location) -> Pending<'a, Result<Text, Unreadable>> {
        Box::pin(read(path_of(location)))
    }

    fn revision(&self, location: &Location) -> Option<Revision> {
        revision(path_of(location))
    }

    fn render_base(&self, location: &Location) -> RenderBase {
        RenderBase {
            files: &arto_markdown::FileSystem,
            path: path_of(location).to_path_buf(),
        }
    }

    fn fetch<'a>(
        &'a self,
        document: &'a Location,
        target: &'a Path,
        limit: u64,
    ) -> Pending<'a, Option<Fetched>> {
        // The render found the file on this disk already, and named it by
        // where it is; a name relative to the document is read from beside
        // it.
        let path = path_of(document)
            .parent()
            .map_or_else(|| target.to_path_buf(), |dir| dir.join(target));
        Box::pin(async move {
            fetch(&path, limit).map(|bytes| Fetched {
                media_type: None,
                bytes,
            })
        })
    }

    fn resolve<'a>(
        &'a self,
        from: &'a Location,
        target: &'a str,
    ) -> Pending<'a, Result<Option<Location>, SourceError>> {
        // The disk always answers: a file is there or it is not.
        Box::pin(async move { Ok(resolve(path_of(from), target)) })
    }

    fn watch_document(&self, location: &Location) -> Result<Subscription, WatcherError> {
        watch_document(path_of(location))
    }

    fn watch_listing(&self, location: &Location) -> Result<Subscription, WatcherError> {
        watch_listing(path_of(location))
    }

    fn start_search(&self, scope: &Location, all_files: bool) {
        crate::files::ensure(path_of(scope), all_files);
    }

    fn search(
        &self,
        scope: &Location,
        query: &str,
        all_files: bool,
        limit: usize,
    ) -> Vec<Location> {
        search(path_of(scope), &Query::new(query), all_files, limit)
    }

    fn search_is_partial(&self, scope: &Location, all_files: bool) -> bool {
        crate::files::listing(path_of(scope), all_files).is_some_and(|listing| listing.truncated)
    }

    fn search_changes(&self) -> broadcast::Receiver<()> {
        crate::files::FILES_CHANGED.subscribe()
    }

    // A file is read afresh every time; nothing is held to drop.
    fn refresh(&self, _: &Location) {}
}

/// A file on this machine can be shown in the Finder, ticked, and is in a
/// folder that can be searched.
pub(super) const CAPABILITIES: Capabilities = Capabilities {
    write_tasks: true,
    backlinks: true,
    search: true,
    persist_text: true,
};

fn kind(path: &Path) -> Option<ItemKind> {
    let metadata = fs::metadata(path).ok()?;
    Some(if metadata.is_dir() {
        ItemKind::Container
    } else {
        ItemKind::Document
    })
}

fn name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// The entries of the folder at `path`: folders first, then files, each
/// alphabetical.
///
/// The type of each entry is the one `readdir()` reported, which on macOS
/// costs no `stat()` and so raises no permission prompt for a protected
/// folder (`~/Music`); only a symlink is followed, to draw it as what it
/// points at.
fn listing(path: &Path) -> Listing {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::error!(?path, %error, "Failed to read directory");
            return Listing::Failed(error.to_string());
        }
    };
    let mut items: Vec<(PathBuf, bool)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    tracing::debug!(?error, path = ?entry.path(), "Skipping inaccessible entry");
                    return None;
                }
            };
            let is_dir = if file_type.is_symlink() {
                match fs::metadata(entry.path()) {
                    Ok(metadata) => metadata.is_dir(),
                    Err(error) => {
                        tracing::debug!(?error, path = ?entry.path(), "Failed to resolve symlink");
                        false
                    }
                }
            } else {
                file_type.is_dir()
            };
            Some((entry.path(), is_dir))
        })
        .collect();
    items.sort_by(|(a, a_is_dir), (b, b_is_dir)| match (a_is_dir, b_is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a.file_name().cmp(&b.file_name()),
    });
    Listing::Ready(
        items
            .into_iter()
            .map(|(path, is_dir)| Item {
                name: name(&path).unwrap_or_else(|| path.display().to_string()),
                kind: if is_dir {
                    ItemKind::Container
                } else {
                    ItemKind::Document
                },
                markdown: !is_dir && is_markdown_file(&path),
                location: Location::Local(path),
            })
            .collect(),
    )
}

async fn read(path: &Path) -> Result<Text, Unreadable> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Text {
            text,
            markdown: is_markdown_file(path),
        }),
        Err(error) => {
            tracing::warn!(?path, %error, "Failed to read file as text");
            Err(Unreadable::from(&error))
        }
    }
}

/// The bytes of `path`, read now rather than when the document naming it
/// was rendered, so bounded again: by now the file may have grown, or been
/// replaced by something else entirely.
fn fetch(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path)
        .inspect_err(|error| tracing::debug!(?path, %error, "Image could not be opened"))
        .ok()?;

    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        tracing::debug!(?path, limit, "Image is over the size limit");
        return None;
    }
    Some(bytes)
}

/// A link resolves against the folder of the document it is written in,
/// and leads to the file there, canonicalized.
fn resolve(from: &Path, target: &str) -> Option<Location> {
    let base_dir = from
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    crate::link_target::resolve_link_path(&base_dir, target).map(Location::Local)
}

fn watch_document(path: &Path) -> Result<Subscription, WatcherError> {
    FILE_WATCHER.watch(path).map(Subscription::Document)
}

/// Only the folder itself is watched, not what is under it: a folder that
/// is open in the panel is the one that has to be drawn again.
fn watch_listing(path: &Path) -> Result<Subscription, WatcherError> {
    FILE_WATCHER
        .watch_directory_non_recursive(path)
        .map(Subscription::Listing)
}

fn search(root: &Path, query: &Query, all_files: bool, limit: usize) -> Vec<Location> {
    match crate::files::listing(root, all_files) {
        Some(listing) => search_listing(&listing, query, limit),
        None => Vec::new(),
    }
}

/// The files of `listing` a query names, best first.
///
/// Matched against the path relative to the folder listed: the folder is
/// the same for every candidate, so its name is noise in the middle of
/// every haystack — and once it scores, noise that reorders the answer.
pub(crate) fn search_listing(
    listing: &crate::files::Listing,
    query: &Query,
    limit: usize,
) -> Vec<Location> {
    if query.is_empty() {
        return Vec::new();
    }
    // Ranked as references and cloned only once the list is cut to size:
    // this is the one candidate list that can run to thousands, and it is
    // ranked again on every keystroke.
    let ranked = listing
        .files
        .iter()
        .filter_map(|path| Some((query.rank_path(listing.relative(path))?, path)));
    best(ranked, limit)
        .into_iter()
        .map(Location::from)
        .collect()
}

/// What the file at `path` is now: when it was last written and how long it
/// is, which is all a change to it can be told by without reading it.
fn revision(path: &Path) -> Option<Revision> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(Revision {
        tag: format!("{:?}/{}", metadata.modified().ok(), metadata.len()),
        len: Some(metadata.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn names(listed: Listing) -> Vec<(String, ItemKind, bool)> {
        listed
            .items()
            .iter()
            .cloned()
            .map(|item| (item.name, item.kind, item.markdown))
            .collect()
    }

    #[test]
    fn the_trail_names_the_root_then_the_folders_down_to_the_document() {
        let at = |path: &str| Location::from(Path::new(path));

        assert_eq!(
            Disk.trail(
                &at("/home/reader/arto"),
                &at("/home/reader/arto/docs/design/a.md")
            ),
            Some(vec!["arto".into(), "docs".into(), "design".into()])
        );
        assert_eq!(
            Disk.trail(&at("/home/reader/arto"), &at("/home/reader/arto/a.md")),
            Some(vec!["arto".into()])
        );
        assert_eq!(
            Disk.trail(&at("/home/reader/arto"), &at("/elsewhere/a.md")),
            None
        );
    }

    #[test]
    fn the_trail_finds_a_root_however_it_is_spelled() {
        let at = |path: &str| Location::from(Path::new(path));

        assert_eq!(
            Disk.trail(&at("/w/arto/../arto"), &at("/w/arto/docs/a.md")),
            Some(vec!["arto".into(), "docs".into()])
        );
    }

    #[test]
    fn a_folder_lists_its_folders_first_then_its_files_each_alphabetical() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("zeta")).unwrap();
        fs::create_dir(dir.path().join("alpha")).unwrap();
        fs::write(dir.path().join("b.md"), "").unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();
        fs::write(dir.path().join(".hidden.md"), "").unwrap();

        assert_eq!(
            names(listing(dir.path())),
            [
                ("alpha".into(), ItemKind::Container, false),
                ("zeta".into(), ItemKind::Container, false),
                (".hidden.md".into(), ItemKind::Document, true),
                ("a.txt".into(), ItemKind::Document, false),
                ("b.md".into(), ItemKind::Document, true),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_listed_as_what_it_points_at() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join("dangling")).unwrap();

        assert_eq!(
            names(listing(dir.path())),
            [
                ("link".into(), ItemKind::Container, false),
                ("real".into(), ItemKind::Container, false),
                ("dangling".into(), ItemKind::Document, false),
            ]
        );
    }

    #[tokio::test]
    async fn a_file_is_read_as_markdown_by_its_extension() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.md"), "# A\n").unwrap();
        fs::write(dir.path().join("a.txt"), "text").unwrap();

        assert_eq!(
            read(&dir.path().join("a.md")).await,
            Ok(Text {
                text: "# A\n".into(),
                markdown: true
            })
        );
        assert!(!read(&dir.path().join("a.txt")).await.unwrap().markdown);
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_read_says_why() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();

        assert_eq!(
            read(&dir.path().join("gone.md")).await,
            Err(Unreadable::Missing)
        );
        assert_eq!(
            read(&dir.path().join("binary.md")).await,
            Err(Unreadable::NotText)
        );
    }

    #[test]
    fn a_file_is_fetched_only_within_the_limit() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.png"), [1, 2, 3]).unwrap();

        assert_eq!(fetch(&dir.path().join("a.png"), 3), Some(vec![1, 2, 3]));
        assert_eq!(fetch(&dir.path().join("a.png"), 2), None);
        assert_eq!(fetch(&dir.path().join("gone.png"), 3), None);
    }

    #[test]
    fn a_link_resolves_against_the_folder_of_the_document_it_is_in() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("other.md"), "").unwrap();
        let current = dir.path().join("sub").join("doc.md");

        assert_eq!(
            resolve(&current, "../other.md"),
            Some(Location::from(
                dir.path().join("other.md").canonicalize().unwrap()
            ))
        );
        assert_eq!(resolve(&current, "missing.md"), None);
    }

    #[test]
    fn an_absolute_link_resolves_to_itself() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("other.md");
        fs::write(&target, "").unwrap();

        assert_eq!(
            resolve(Path::new("/elsewhere/doc.md"), target.to_str().unwrap()),
            Some(Location::from(target.canonicalize().unwrap()))
        );
    }

    #[test]
    fn a_search_ranks_files_by_their_path_under_the_folder() {
        let listing = crate::files::Listing {
            root: PathBuf::from("/notes"),
            all_files: false,
            files: vec![
                PathBuf::from("/notes/notes.md"),
                PathBuf::from("/notes/guide/setup.md"),
                PathBuf::from("/notes/setup.md"),
            ],
            truncated: false,
        };

        assert_eq!(
            search_listing(&listing, &Query::new("setup"), 10),
            [
                Location::from(Path::new("/notes/setup.md")),
                Location::from(Path::new("/notes/guide/setup.md")),
            ]
        );
        assert_eq!(search_listing(&listing, &Query::new("setup"), 1).len(), 1);
        assert!(search_listing(&listing, &Query::new(""), 10).is_empty());
    }

    #[tokio::test]
    async fn a_file_a_document_names_is_fetched_from_beside_it() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("images")).unwrap();
        fs::write(dir.path().join("images/a.png"), [1, 2]).unwrap();
        let document = Location::from(dir.path().join("doc.md"));
        let absolute = dir.path().join("images/a.png");

        let relative = Disk.fetch(&document, Path::new("images/a.png"), 10).await;
        let found = Disk.fetch(&document, &absolute, 10).await;

        let expected = Some(Fetched {
            media_type: None,
            bytes: vec![1, 2],
        });
        assert_eq!(relative, expected);
        assert_eq!(found, expected);
        assert_eq!(
            Disk.fetch(&document, Path::new("images/gone.png"), 10)
                .await,
            None
        );
    }

    /// A name the filesystem allows but UTF-8 cannot spell — on Linux — is
    /// still fetched: the path is handed over as a path, not as text.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_file_whose_name_is_not_utf_8_is_fetched() {
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::new().unwrap();
        let image = dir
            .path()
            .join(std::ffi::OsStr::from_bytes(b"chart-\xff.png"));
        fs::write(&image, [7]).unwrap();
        let document = Location::from(dir.path().join("doc.md"));

        let fetched = Disk.fetch(&document, &image, 10).await;

        assert_eq!(fetched.map(|fetched| fetched.bytes), Some(vec![7]));
    }

    #[test]
    fn a_file_s_revision_changes_with_it() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a.md");
        fs::write(&path, "one").unwrap();
        let before = revision(&path).unwrap();

        fs::write(&path, "three").unwrap();
        let after = revision(&path).unwrap();

        assert_eq!(before.len, Some(3));
        assert_ne!(before, after);
        assert_eq!(revision(dir.path()), None);
        assert_eq!(revision(&dir.path().join("gone.md")), None);
    }

    #[test]
    fn a_search_is_given_what_the_reader_typed() {
        let dir = TempDir::new().unwrap();
        let scope = Location::from(dir.path());

        // Nothing has been searched yet; what has not arrived is not there.
        assert!(Disk.search(&scope, "setup", false, 10).is_empty());
        assert!(!Disk.search_is_partial(&scope, false));
    }

    #[test]
    fn a_missing_file_is_nothing() {
        assert_eq!(kind(Path::new("/nowhere/at/all")), None);
        assert_eq!(name(Path::new("/")), None);
    }
}
