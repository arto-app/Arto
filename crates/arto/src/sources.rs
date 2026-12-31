//! The sources documents come from, behind one interface.
//!
//! Everything the reader does with a document — list what is beside it,
//! read it, draw the files it names, follow its links, notice it change,
//! search everything around it — is asked of its [`Source`] here, and
//! [`source_of`] is the one place that decides which source a [`Location`]
//! belongs to (see
//! `docs/adr/20261202-read-the-disk-through-the-interface-a-mounted-source-is-read-through.md`).
//! The disk is one source, answering in Arto's own process ([`disk`]).
//!
//! The interface is the one a driver speaks, so a source elsewhere fits it
//! as the disk does:
//!
//! - What is slow to answer is answered from what the source holds: a
//!   [`Listing`] or a search is a snapshot, which may still be
//!   [`Listing::Loading`]; when more arrives, the source says so on what
//!   [`watch_listing`] and [`search_changes`] hand out, and the reader asks
//!   again.
//! - What only some sources can do is one of their [`Capabilities`], which
//!   a feature consults; a feature never decides it by which source a
//!   document is in. A file's path is one of those: [`local_path`] answers
//!   it for what only a file on this machine has — a place in the Finder, a
//!   path to copy, a folder to stand in.

pub mod disk;
pub mod mount;

#[cfg(test)]
pub(crate) use disk::search_listing;

use crate::state::Unreadable;
use crate::watcher::{Changes, Watch, WatcherError, FILE_WATCHER};
use arto_types::Location;
use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;
use tokio::sync::broadcast;

/// A source's answer that may take a round trip.
pub type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What an entry of a source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// Something to read.
    Document,
    /// Something with entries under it.
    Container,
    /// Both at once: a page with pages under it.
    Both,
}

impl ItemKind {
    /// Whether it can be read.
    pub fn is_document(self) -> bool {
        matches!(self, Self::Document | Self::Both)
    }

    /// Whether it can be opened to show what is under it.
    pub fn is_container(self) -> bool {
        matches!(self, Self::Container | Self::Both)
    }
}

/// One entry under a container, as the panel draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub location: Location,
    pub name: String,
    pub kind: ItemKind,
    /// Whether the document is Markdown, which is rendered, rather than
    /// other text, which is shown as it is.
    pub markdown: bool,
}

/// What is under a container, as far as its source has said.
#[derive(Debug, Clone, PartialEq)]
pub enum Listing {
    /// The entries, in the order the panel draws them.
    Ready(Vec<Item>),
    /// Asked for, and not answered yet; the source says when it is.
    Loading,
    /// The source could not say, in words for the reader.
    Failed(String),
}

impl Listing {
    /// The entries, or none while there are none to show.
    pub fn items(&self) -> &[Item] {
        match self {
            Self::Ready(items) => items,
            Self::Loading | Self::Failed(_) => &[],
        }
    }
}

/// A document's text, as its source gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    /// Whether it is rendered as Markdown, or shown as the text it is.
    pub markdown: bool,
}

/// What a document is rendered with: the files it names, as its source
/// answers for them, and the path it is rendered as being at, which its
/// relative links and images resolve against.
///
/// Rendering is synchronous, so a source whose files are a round trip away
/// answers `stat` without asking — the render only needs to know a file to
/// defer — and the bytes are asked for through [`fetch`] when the page
/// draws the image.
pub struct RenderBase {
    pub files: &'static dyn arto_markdown::Files,
    pub path: PathBuf,
}

/// A file a document names, as its source gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    /// The media type the source says it is; `None` leaves it to the one
    /// the render read off its name.
    pub media_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// What a document was when it was read, for telling whether it has changed
/// since without reading it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// Different whenever the document is.
    pub tag: String,
    /// Its size, when the source knows it without reading it.
    pub len: Option<u64>,
}

/// Why a source could not answer, in words for the reader.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SourceError {
    pub message: String,
    /// The reader has to sign in first; the message says how.
    pub sign_in_required: bool,
}

/// What a source can do beyond listing, reading and following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// A ticked task can be written back into the document.
    pub write_tasks: bool,
    /// The documents linking to one can be looked for.
    pub backlinks: bool,
    /// Everything the source holds can be searched by name.
    pub search: bool,
    /// What it gives may be kept on this disk — a copy of a document's
    /// text, what a lens answered about it. A source whose documents must
    /// stay where they are says no, and they are kept in memory only.
    pub persist_text: bool,
}

/// What tells a component that something it shows changed in its source.
pub enum Subscription {
    /// A file's watch.
    Document(Watch<()>),
    /// A folder's watch.
    Listing(Watch<Vec<PathBuf>>),
    /// The watch of the folder `file` belongs in, for a file that is not there.
    Return {
        folder: Watch<Vec<PathBuf>>,
        file: PathBuf,
    },
    /// A source's word on [`announce`], about `at`.
    Announced {
        changes: broadcast::Receiver<Option<Location>>,
        at: Location,
    },
}

impl Changes for Subscription {
    type Item = ();

    async fn recv(&mut self) -> Option<()> {
        match self {
            Self::Document(watch) => watch.recv().await,
            Self::Listing(watch) => watch.recv().await.map(|_| ()),
            Self::Return { folder, file } => loop {
                if folder.recv().await?.contains(file) {
                    return Some(());
                }
            },
            Self::Announced { changes, at } => loop {
                match changes.recv().await {
                    // `None` is anything at all.
                    Ok(changed) if changed.as_ref().is_none_or(|changed| changed == at) => {
                        return Some(())
                    }
                    Ok(_) => {}
                    // What was missed may have been this one.
                    Err(broadcast::error::RecvError::Lagged(_)) => return Some(()),
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            },
        }
    }
}

static ANNOUNCED: LazyLock<broadcast::Sender<Option<Location>>> =
    LazyLock::new(|| broadcast::channel(64).0);

static NAMES: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(16).0);

/// Say that anything a source answered may have changed.
pub fn announce_everything() {
    let _ = ANNOUNCED.send(None);
}

/// Say that the names a source gives its documents may have changed — it
/// learned a title — so whatever draws names draws them again.
pub fn announce_names() {
    let _ = NAMES.send(());
}

/// Told whenever [`announce_names`] is.
pub fn names_changed() -> broadcast::Receiver<()> {
    NAMES.subscribe()
}

/// Say that what a source answered for `location` — a listing, a document —
/// changed or has arrived, to whoever holds a [`Subscription::Announced`]
/// on it.
pub fn announce(location: Location) {
    let _ = ANNOUNCED.send(Some(location));
}

/// A subscription to what [`announce`] says about `at`.
pub fn announced(at: Location) -> Subscription {
    Subscription::Announced {
        changes: ANNOUNCED.subscribe(),
        at,
    }
}

/// One source of documents: everything the reader asks of one.
pub trait Source: Send + Sync {
    fn capabilities(&self, location: &Location) -> Capabilities;

    /// The file `location` is, for what only a file on this machine has.
    fn local_path<'a>(&self, location: &'a Location) -> Option<&'a Path>;

    /// Where the source itself shows `location` in a browser, when it has
    /// such a page.
    fn url(&self, location: &Location) -> Option<String>;

    /// What `location` is, or `None` when the source has nothing there.
    fn kind(&self, location: &Location) -> Option<ItemKind>;

    /// `location`'s own name; `None` for the top of a source.
    fn name(&self, location: &Location) -> Option<String>;

    /// The container `location` is in.
    fn parent(&self, location: &Location) -> Option<Location>;

    /// The names from `root`, its own first, down to the container that
    /// holds `location`: where a document is, as the reader reached it.
    /// `None` when `location` is not under `root`.
    fn trail(&self, root: &Location, location: &Location) -> Option<Vec<String>>;

    /// `location` as the source spells it, which is how the lists that hold
    /// documents keep it.
    fn true_location(&self, location: &Location) -> Location;

    /// The one spelling two ways of reaching a document agree on.
    fn canonical(&self, location: &Location) -> Location;

    /// What is under `location`, as far as the source holds it; asking
    /// starts fetching what it does not.
    fn listing(&self, location: &Location) -> Listing;

    fn read<'a>(&'a self, location: &'a Location) -> Pending<'a, Result<Text, Unreadable>>;

    /// What the document at `location` was, without reading it.
    fn revision(&self, location: &Location) -> Option<Revision>;

    fn render_base(&self, location: &Location) -> RenderBase;

    /// The file `target` — the path its render found it at, which a source
    /// rendering against a path of its own maps back to its name — that the
    /// document at `document` names, if it is no more than `limit` bytes.
    fn fetch<'a>(
        &'a self,
        document: &'a Location,
        target: &'a Path,
        limit: u64,
    ) -> Pending<'a, Option<Fetched>>;

    /// Where the link `target`, written in `from` with its fragment split
    /// off, leads: somewhere, nowhere, or the source could not say.
    fn resolve<'a>(
        &'a self,
        from: &'a Location,
        target: &'a str,
    ) -> Pending<'a, Result<Option<Location>, SourceError>>;

    fn watch_document(&self, location: &Location) -> Result<Subscription, WatcherError>;

    fn watch_listing(&self, location: &Location) -> Result<Subscription, WatcherError>;

    /// Start searching under `scope` if it has not been lately.
    fn start_search(&self, scope: &Location, all_files: bool);

    /// The documents under `scope` that `query`, as the reader typed it,
    /// names — best first, at most `limit` — as far as the source has
    /// searched.
    fn search(&self, scope: &Location, query: &str, all_files: bool, limit: usize)
        -> Vec<Location>;

    /// Whether what the source searched under `scope` stops short of all
    /// there is.
    fn search_is_partial(&self, scope: &Location, all_files: bool) -> bool;

    /// Told whenever a search has found more.
    fn search_changes(&self) -> broadcast::Receiver<()>;

    /// Drop what the source holds for `location` — its text, its listing,
    /// a failure to reach it — so the next ask goes to the source itself:
    /// what the reader means by reloading.
    fn refresh(&self, location: &Location);
}

/// A root a source puts in the panel of its own accord, beside the folders
/// the reader keeps: the top of a mounted source. It comes from where the
/// source is configured, so it is never kept among the persisted roots.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtraRoot {
    /// What tells its group from the others, for as long as the app runs.
    pub id: &'static str,
    /// What the panel heads its group with.
    pub label: String,
    pub location: Location,
}

/// The roots sources put in the panel. The disk puts none: its folders are
/// the reader's to keep.
pub fn extra_roots() -> Vec<ExtraRoot> {
    mount::extra_roots()
}

/// The source `location` belongs to — the one place that decides.
pub fn source_of(location: &Location) -> &'static dyn Source {
    match location {
        Location::Local(_) => &disk::Disk,
        Location::Remote(_) => &*mount::MOUNT,
    }
}

pub fn refresh(location: &Location) {
    source_of(location).refresh(location);
}

pub fn capabilities(location: &Location) -> Capabilities {
    source_of(location).capabilities(location)
}

pub fn local_path(location: &Location) -> Option<&Path> {
    source_of(location).local_path(location)
}

pub fn url(location: &Location) -> Option<String> {
    source_of(location).url(location)
}

pub fn kind(location: &Location) -> Option<ItemKind> {
    source_of(location).kind(location)
}

pub fn name(location: &Location) -> Option<String> {
    source_of(location).name(location)
}

pub fn parent(location: &Location) -> Option<Location> {
    source_of(location).parent(location)
}

pub fn trail(root: &Location, location: &Location) -> Option<Vec<String>> {
    source_of(location).trail(root, location)
}

/// `location` and the containers above it, nearest first.
pub fn ancestors(location: &Location) -> impl Iterator<Item = Location> {
    up_from(location.clone(), parent)
}

/// `start` and what holds it, up to the top, each once: a source whose
/// documents moved may for a while say two containers hold each other, and
/// a walk up them would otherwise never end.
pub(crate) fn up_from(
    start: Location,
    parent: impl Fn(&Location) -> Option<Location>,
) -> impl Iterator<Item = Location> {
    let mut seen = HashSet::new();
    std::iter::successors(Some(start), move |at| parent(at))
        .take_while(move |at| seen.insert(at.clone()))
}

/// Whether `location` is `ancestor` or under it.
///
/// The two may be one document spelled two ways — a mount's row and the
/// key its top goes by — which no walk up the parents shows.
pub fn is_within(location: &Location, ancestor: &Location) -> bool {
    ancestors(location).any(|at| at == *ancestor) || canonical(location) == canonical(ancestor)
}

pub fn true_location(location: &Location) -> Location {
    source_of(location).true_location(location)
}

pub fn canonical(location: &Location) -> Location {
    source_of(location).canonical(location)
}

pub fn listing(location: &Location) -> Listing {
    source_of(location).listing(location)
}

pub async fn read(location: &Location) -> Result<Text, Unreadable> {
    source_of(location).read(location).await
}

pub fn revision(location: &Location) -> Option<Revision> {
    source_of(location).revision(location)
}

pub fn render_base(location: &Location) -> RenderBase {
    source_of(location).render_base(location)
}

pub async fn fetch(document: &Location, target: &Path, limit: u64) -> Option<Fetched> {
    source_of(document).fetch(document, target, limit).await
}

pub async fn resolve(from: &Location, target: &str) -> Result<Option<Location>, SourceError> {
    source_of(from).resolve(from, target).await
}

pub fn watch_document(location: &Location) -> Result<Subscription, WatcherError> {
    source_of(location).watch_document(location)
}

/// Tell when the document at `location`, which could not be read, may be
/// there to read again.
///
/// A file is looked for in its folder: a watch on the file itself is a watch
/// on nothing while it is gone, and on Linux it does not outlive the file.
pub fn watch_for_return(location: &Location) -> Result<Subscription, WatcherError> {
    match local_path(location).and_then(|file| Some((file, file.parent()?))) {
        Some((file, folder)) => Ok(Subscription::Return {
            folder: FILE_WATCHER.watch_directory_non_recursive(folder)?,
            file: file.to_path_buf(),
        }),
        None => watch_document(location),
    }
}

pub fn watch_listing(location: &Location) -> Result<Subscription, WatcherError> {
    source_of(location).watch_listing(location)
}

pub fn start_search(scope: &Location, all_files: bool) {
    source_of(scope).start_search(scope, all_files);
}

pub fn search(scope: &Location, query: &str, all_files: bool, limit: usize) -> Vec<Location> {
    source_of(scope).search(scope, query, all_files, limit)
}

pub fn search_is_partial(scope: &Location, all_files: bool) -> bool {
    source_of(scope).search_is_partial(scope, all_files)
}

pub fn search_changes(scope: &Location) -> broadcast::Receiver<()> {
    source_of(scope).search_changes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn a_file_is_answered_for_by_the_disk() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.md"), "# A\n").unwrap();
        let file = Location::from(dir.path().join("a.md"));

        assert_eq!(local_path(&file), Some(dir.path().join("a.md").as_path()));
        assert_eq!(kind(&file), Some(ItemKind::Document));
        assert_eq!(name(&file), Some("a.md".to_string()));
        assert_eq!(parent(&file), Some(Location::from(dir.path())));
        assert_eq!(capabilities(&file), disk::CAPABILITIES);
        assert_eq!(url(&file), None);
    }

    #[test]
    fn listing_a_folder_lists_its_entries() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.md"), "").unwrap();

        let listed = listing(&Location::from(dir.path()));

        assert_eq!(listed.items().len(), 1);
        assert_eq!(
            listed.items()[0].location,
            Location::from(dir.path().join("a.md"))
        );
    }

    #[test]
    fn a_folder_that_cannot_be_listed_says_why_and_has_nothing_under_it() {
        let gone = Location::from(Path::new("/nowhere/at/all"));

        let listed = listing(&gone);

        assert!(matches!(listed, Listing::Failed(_)), "{listed:?}");
        assert!(listed.items().is_empty());
        assert!(Listing::Loading.items().is_empty());
    }

    #[test]
    fn a_page_with_pages_under_it_is_both_read_and_opened() {
        assert!(ItemKind::Both.is_document() && ItemKind::Both.is_container());
        assert!(!ItemKind::Document.is_container());
        assert!(!ItemKind::Container.is_document());
    }

    #[test]
    fn a_walk_up_containers_that_hold_each_other_ends() {
        let at = |path: &str| Location::from(Path::new(path));
        let parent = |location: &Location| {
            Some(if *location == at("/a") {
                at("/b")
            } else {
                at("/a")
            })
        };

        let walked: Vec<Location> = up_from(at("/doc.md"), parent).collect();

        assert_eq!(walked, [at("/doc.md"), at("/a"), at("/b")]);
    }

    #[test]
    fn a_location_is_within_itself_and_what_holds_it() {
        let file = Location::from(Path::new("/w/docs/a.md"));

        assert!(is_within(&file, &file));
        assert!(is_within(&file, &Location::from(Path::new("/w"))));
        assert!(!is_within(&file, &Location::from(Path::new("/elsewhere"))));
    }

    #[tokio::test]
    async fn an_announcement_reaches_the_subscription_for_its_location_only() {
        let at = Location::from(Path::new("/announced/here"));
        let mut subscription = announced(at.clone());

        announce(Location::from(Path::new("/announced/elsewhere")));
        announce(at);

        assert_eq!(subscription.recv().await, Some(()));
    }
}
