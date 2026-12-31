//! A mounted source, as a source: documents a driver brings in, answered
//! through the app's registry of drivers (`crate::mounts`).
//!
//! Everything slow is answered from what the registry holds. What it does
//! not hold yet is asked for on a thread of its own — `Loading` meanwhile —
//! and announced once it has come, as are the driver's own change notices.
//!
//! The top of a source is drawn before its driver has started, so the
//! mount's own row is named by the empty key; once the driver has said what
//! the top is, that row answers for its key.

use super::{
    announce, announce_everything, announce_names, announced, Capabilities, ExtraRoot, Fetched,
    Item, ItemKind, Listing, Pending, RenderBase, Revision, Source, SourceError, Subscription,
    Text,
};
use crate::mounts::{reader_message, Failure, Listed, MountStatus, Registry, MOUNTS};
use crate::state::Unreadable;
use crate::watcher::WatcherError;
use arto_driver::{Entry, EntryKind};
use arto_extension::Store;
use arto_types::{Location, RemoteLocation};
use parking_lot::Mutex;
use percent_encoding::{percent_decode_str, percent_encode, NON_ALPHANUMERIC};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock};
use tokio::sync::broadcast;

/// The mount source every window shares, over the app's registry.
pub static MOUNT: LazyLock<MountSource> = LazyLock::new(|| {
    let source = MountSource::new(MOUNTS.clone());
    source.forward_changes();
    source
});

/// The roots the configured mounts put in the panel: one per mount whose
/// driver is there to be started, at the top of its source. A mount whose
/// extension is not installed stays in the configuration, named in
/// Preferences > Drivers and nowhere else, until the extension is added.
pub(super) fn extra_roots() -> Vec<ExtraRoot> {
    extra_roots_of(&crate::mounts::configured(), crate::extensions::store())
}

fn extra_roots_of(mounts: &[crate::config::Mount], extensions: &Store) -> Vec<ExtraRoot> {
    mounts
        .iter()
        .filter(|mount| {
            mount
                .driver
                .as_ref()
                .is_none_or(|id| extensions.get(id).is_some())
        })
        .map(|mount| ExtraRoot {
            id: crate::mounts::intern(&mount.id),
            label: mount.label.clone(),
            location: Location::Remote(top(&mount.id)),
        })
        .collect()
}

/// The mount's own row: the top of its source, before and after its driver
/// says what the top's key is.
fn top(mount: &str) -> RemoteLocation {
    RemoteLocation::new(mount, "")
}

/// The location a mount source is asked about. Every one is its own (see
/// [`super::source_of`]); a file is never asked of it.
fn remote(location: &Location) -> Option<&RemoteLocation> {
    match location {
        Location::Remote(at) => Some(at),
        Location::Local(_) => None,
    }
}

/// The files a mounted document names, which the renderer is given: none
/// on this disk. A document or an image it names is taken to be there, so
/// the render keeps its links and defers its images, asked for by name
/// through [`Source::fetch`] when the page draws them.
struct Named;

impl arto_markdown::Files for Named {
    fn stat(&self, path: &Path) -> Option<arto_markdown::FileStat> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        let named = crate::utils::file::is_markdown_file(path)
            || matches!(
                extension.as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" | "ico" | "avif"
            );
        // Its size is not known until it is fetched, which is bounded then;
        // an empty file is one the renderer drops, so it is said to be one
        // byte.
        named.then(|| arto_markdown::FileStat {
            path: path.to_path_buf(),
            len: 1,
            modified: None,
        })
    }

    fn read(&self, _: &Path, _: u64) -> Option<Vec<u8>> {
        None
    }
}

/// The folder a mounted document is rendered in: one named after the
/// document, with one below it named after its revision. The renderer tells
/// images apart by the path they are found at, so the same name in two
/// documents — or in one document before and after it changed — is two
/// images; and what is below the folder is the name as it was written.
///
/// The renderer sets the document itself at [`RENDERED_AS`] in that folder,
/// which a link to its own fragment, shown on another document's page,
/// names.
fn render_dir(document: &Location, revision: &str) -> PathBuf {
    Path::new(".")
        .join(encoded(&document.to_string()))
        .join(format!("r{}", encoded(revision)))
}

fn encoded(text: &str) -> String {
    percent_encode(text.as_bytes(), NON_ALPHANUMERIC).to_string()
}

const RENDERED_AS: &str = "document";

/// The document whose render folder `path` is in, and the name below it.
fn rendered_in(path: &Path) -> Option<(Location, &str)> {
    let mut parts = path.components();
    if parts.next()? != Component::CurDir {
        return None;
    }
    let Component::Normal(document) = parts.next()? else {
        return None;
    };
    let document = percent_decode_str(document.to_str()?)
        .decode_utf8()
        .ok()?
        .parse()
        .ok()?;
    // The revision it was rendered at, which may since have moved on.
    match parts.next()? {
        Component::Normal(revision) if revision.to_str()?.starts_with('r') => {}
        _ => return None,
    }
    Some((document, parts.as_path().to_str()?))
}

/// The name `document` gave a file, from the path its render found it at.
fn name_of<'a>(document: &Location, path: &'a Path) -> Option<&'a str> {
    rendered_in(path)
        .filter(|(rendered, _)| rendered == document)
        .map(|(_, name)| name)
}

pub struct MountSource {
    registry: Registry,
    /// Shared with the threads that answer what is not held yet.
    asked: Arc<Asked>,
}

/// What has been asked of the drivers and not answered yet, and what
/// searches found.
#[derive(Default)]
struct Asked {
    listings: Mutex<HashSet<RemoteLocation>>,
    /// What searches found, by mount and query.
    found: Mutex<HashMap<(String, String), Vec<Location>>>,
    searches: Mutex<HashSet<(String, String)>>,
    /// How many times what was found in each mount was dropped: a search
    /// begun before is out of date by the time it answers, and not kept.
    generations: Mutex<HashMap<String, u64>>,
}

impl Asked {
    fn generation(&self, mount: &str) -> u64 {
        self.generations
            .lock()
            .get(mount)
            .copied()
            .unwrap_or_default()
    }

    /// Drop what was found in `mount`.
    fn forget_found(&self, mount: &str) {
        self.found.lock().retain(|(of, _), _| of != mount);
        *self
            .generations
            .lock()
            .entry(mount.to_string())
            .or_default() += 1;
    }
}

impl MountSource {
    pub(crate) fn new(registry: Registry) -> Self {
        Self {
            registry,
            asked: Arc::default(),
        }
    }

    /// Told whenever a search has found more.
    fn searched() -> &'static broadcast::Sender<()> {
        static SEARCHED: LazyLock<broadcast::Sender<()>> =
            LazyLock::new(|| broadcast::channel(16).0);
        &SEARCHED
    }

    /// Pass on what the drivers say changed, and the titles they teach, to
    /// whoever draws them.
    fn forward_changes(&self) {
        let (registry, asked) = (self.registry.clone(), self.asked.clone());
        std::thread::spawn(move || {
            let mut changes = registry.subscribe();
            loop {
                let change = match changes.blocking_recv() {
                    Ok(change) => change,
                    // Notices were missed, which may have been about
                    // anything.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        asked.found.lock().clear();
                        asked
                            .generations
                            .lock()
                            .values_mut()
                            .for_each(|turn| *turn += 1);
                        announce_everything();
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                // A search may find otherwise now — the mount changed, or
                // was started again, or taken away.
                asked.forget_found(&change.mount);
                if change.keys.is_empty() {
                    announce_everything();
                    continue;
                }
                let root = root_entry(&registry, &change.mount).map(|root| root.key);
                for key in change.keys {
                    if root.as_ref() == Some(&key) {
                        announce(Location::Remote(top(&change.mount)));
                    }
                    announce(Location::Remote(RemoteLocation::new(&change.mount, key)));
                }
            }
        });
        let registry = self.registry.clone();
        std::thread::spawn(move || {
            let mut titles = registry.subscribe_titles();
            while let Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) = titles.blocking_recv()
            {
                announce_names();
            }
        });
    }

    /// The key the registry knows `at` by: the top's own key for the
    /// mount's row, once its driver has said it.
    fn key_of(&self, at: &RemoteLocation) -> Option<RemoteLocation> {
        if !at.key.is_empty() {
            return Some(at.clone());
        }
        root_entry(&self.registry, &at.mount).map(|root| RemoteLocation::new(&at.mount, root.key))
    }

    /// Ask for the listing under `at` on a thread of its own, unless it is
    /// asked for already, and announce it when it has come.
    fn ask_listing(&self, location: &Location, at: &RemoteLocation) {
        if !self.asked.listings.lock().insert(at.clone()) {
            return;
        }
        let (registry, asked) = (self.registry.clone(), self.asked.clone());
        let (location, at) = (location.clone(), at.clone());
        std::thread::spawn(move || {
            let listed = started_key(&registry, &at).and_then(|key| registry.children(&key));
            if let Err(failure) = &listed {
                tracing::debug!(%at, %failure, "A mounted source could not list");
            }
            asked.listings.lock().remove(&at);
            announce(location);
        });
    }
}

/// The top of `mount`'s source, once its driver has said.
fn root_entry(registry: &Registry, mount: &str) -> Option<Entry> {
    match registry.status(mount)? {
        MountStatus::Ready(root) => Some(root),
        MountStatus::Idle | MountStatus::Starting | MountStatus::Failed(_) => None,
    }
}

/// The key the registry knows `at` by, starting the driver to learn the
/// top's key when `at` is the mount's row.
fn started_key(registry: &Registry, at: &RemoteLocation) -> Result<RemoteLocation, Failure> {
    if !at.key.is_empty() {
        return Ok(at.clone());
    }
    registry
        .root(&at.mount)
        .map(|root| RemoteLocation::new(&at.mount, root.key))
}

fn item_kind(kind: EntryKind) -> ItemKind {
    match kind {
        EntryKind::Document => ItemKind::Document,
        EntryKind::Container => ItemKind::Container,
        EntryKind::Both => ItemKind::Both,
    }
}

fn source_error(failure: &Failure) -> SourceError {
    SourceError {
        message: reader_message(failure),
        sign_in_required: failure.is_sign_in_required(),
    }
}

/// Run `work` off the async runtime's threads: every registry call waits on
/// a driver.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

impl Source for MountSource {
    fn capabilities(&self, location: &Location) -> Capabilities {
        let search = remote(location)
            .and_then(|at| self.registry.capabilities(&at.mount))
            .is_some_and(|capabilities| capabilities.search);
        Capabilities {
            write_tasks: false,
            backlinks: false,
            search,
            persist_text: false,
        }
    }

    fn local_path<'a>(&self, _: &'a Location) -> Option<&'a Path> {
        None
    }

    fn url(&self, location: &Location) -> Option<String> {
        let at = remote(location)?;
        if at.key.is_empty() {
            return root_entry(&self.registry, &at.mount)?.url;
        }
        self.registry.url(at)
    }

    fn kind(&self, location: &Location) -> Option<ItemKind> {
        let at = remote(location)?;
        if at.key.is_empty() {
            // A folder until its driver has said what the top is: opening
            // it is what starts the driver.
            return Some(
                root_entry(&self.registry, &at.mount)
                    .map_or(ItemKind::Container, |root| item_kind(root.kind)),
            );
        }
        // What has not been listed yet is a document the reader has read —
        // from the history, the stars — which is the only way to it.
        Some(self.registry.kind(at).map_or(ItemKind::Document, item_kind))
    }

    fn name(&self, location: &Location) -> Option<String> {
        let at = remote(location)?;
        if at.key.is_empty() {
            return Some(match root_entry(&self.registry, &at.mount) {
                Some(root) => root.title,
                None => crate::config::CONFIG
                    .read()
                    .mounts
                    .iter()
                    .find(|mount| mount.id == at.mount)
                    .map_or_else(|| at.mount.clone(), |mount| mount.label.clone()),
            });
        }
        Some(self.registry.title(at).unwrap_or_else(|| at.key.clone()))
    }

    fn parent(&self, location: &Location) -> Option<Location> {
        let at = remote(location)?;
        if at.key.is_empty() {
            return None;
        }
        let parent = self.registry.parent(at)?;
        let root = root_entry(&self.registry, &at.mount).map(|root| root.key);
        Some(Location::Remote(if root.as_ref() == Some(&parent.key) {
            top(&at.mount)
        } else {
            parent
        }))
    }

    /// Through the parents the driver has listed; while they are not
    /// known, from the mount's row straight to the document.
    fn trail(&self, root: &Location, location: &Location) -> Option<Vec<String>> {
        let (from, at) = (remote(root)?, remote(location)?);
        if from.mount != at.mount {
            return None;
        }
        let mut names = Vec::new();
        for here in super::up_from(location.clone(), |at| self.parent(at)).skip(1) {
            names.push(self.name(&here).unwrap_or_else(|| here.to_string()));
            if here == *root {
                names.reverse();
                return Some(names);
            }
        }
        from.key
            .is_empty()
            .then(|| vec![self.name(root).unwrap_or_else(|| root.to_string())])
    }

    fn true_location(&self, location: &Location) -> Location {
        self.canonical(location)
    }

    // The mount's row is the top, which may have a key of its own; once
    // that key is known it is the one spelling, so history, stars and
    // highlights do not split between the two.
    fn canonical(&self, location: &Location) -> Location {
        remote(location)
            .and_then(|at| self.key_of(at))
            .map_or_else(|| location.clone(), Location::Remote)
    }

    fn listing(&self, location: &Location) -> Listing {
        let Some(at) = remote(location) else {
            return Listing::Failed(String::new());
        };
        // A driver that failed to start is not started again until the
        // reader asks it to be.
        if let Some(MountStatus::Failed(failure)) = self.registry.status(&at.mount) {
            return Listing::Failed(reader_message(&failure));
        }
        let listed = match self.key_of(at) {
            Some(key) => self.registry.listed(&key),
            None => Listed::Unknown,
        };
        match listed {
            Listed::Ready(entries) => Listing::Ready(
                entries
                    .into_iter()
                    .map(|entry| Item {
                        location: Location::Remote(RemoteLocation::new(&at.mount, &entry.key)),
                        name: entry.title,
                        kind: item_kind(entry.kind),
                        markdown: true,
                    })
                    .collect(),
            ),
            Listed::Failed(failure) => Listing::Failed(reader_message(&failure)),
            Listed::Unknown => {
                self.ask_listing(location, at);
                Listing::Loading
            }
        }
    }

    fn read<'a>(&'a self, location: &'a Location) -> Pending<'a, Result<Text, Unreadable>> {
        Box::pin(async move {
            let at = remote(location)
                .cloned()
                .ok_or_else(|| Unreadable::Other(location.to_string()))?;
            let registry = self.registry.clone();
            let read =
                blocking(move || started_key(&registry, &at).and_then(|key| registry.read(&key)))
                    .await
                    .unwrap_or(Err(Failure::Unreachable(String::new())));
            match read {
                Ok(document) => Ok(Text {
                    text: document.text,
                    markdown: true,
                }),
                Err(failure) => Err(Unreadable::Source(source_error(&failure))),
            }
        })
    }

    fn revision(&self, location: &Location) -> Option<Revision> {
        let key = self.key_of(remote(location)?)?;
        let (tag, len) = self.registry.revision(&key)?;
        Some(Revision {
            tag,
            len: Some(len),
        })
    }

    fn render_base(&self, location: &Location) -> RenderBase {
        static NAMED: Named = Named;
        let revision = self.revision(location).map(|revision| revision.tag);
        RenderBase {
            files: &NAMED,
            // The renderer sets a document in the folder its path is in.
            path: render_dir(location, revision.as_deref().unwrap_or_default()).join(RENDERED_AS),
        }
    }

    fn fetch<'a>(
        &'a self,
        document: &'a Location,
        target: &'a Path,
        limit: u64,
    ) -> Pending<'a, Option<Fetched>> {
        Box::pin(async move {
            let at = self.key_of(remote(document)?)?;
            if !self
                .registry
                .capabilities(&at.mount)
                .is_some_and(|capabilities| capabilities.fetch)
            {
                return None;
            }
            let target = name_of(document, target)?.to_string();
            let registry = self.registry.clone();
            let fetched = blocking(move || registry.fetch(&at, &target)).await?.ok()?;
            (fetched.bytes.len() as u64 <= limit).then_some(Fetched {
                media_type: Some(fetched.media_type),
                bytes: fetched.bytes,
            })
        })
    }

    fn resolve<'a>(
        &'a self,
        from: &'a Location,
        target: &'a str,
    ) -> Pending<'a, Result<Option<Location>, SourceError>> {
        Box::pin(async move {
            // A link that is only a fragment stays in the document.
            if target.is_empty() {
                return Ok(Some(from.clone()));
            }
            // A link from a preview of another document, shown on `from`'s
            // page, is set in that document's render folder: it is that
            // document's link.
            let (from, target) = match rendered_in(Path::new(target)) {
                Some((document, RENDERED_AS)) => return Ok(Some(document)),
                Some((document, name)) => (document, name),
                None => (from.clone(), target),
            };
            let Some(at) = remote(&from).cloned() else {
                return Ok(None);
            };
            let (registry, target) = (self.registry.clone(), target.to_string());
            blocking(move || {
                started_key(&registry, &at).and_then(|key| registry.resolve(&key, &target))
            })
            .await
            .unwrap_or(Err(Failure::Unreachable(String::new())))
            .map_err(|failure| source_error(&failure))
        })
    }

    fn watch_document(&self, location: &Location) -> Result<Subscription, WatcherError> {
        Ok(announced(location.clone()))
    }

    fn watch_listing(&self, location: &Location) -> Result<Subscription, WatcherError> {
        Ok(announced(location.clone()))
    }

    // A driver searches when asked; there is nothing to start.
    fn start_search(&self, _: &Location, _: bool) {}

    fn search(&self, scope: &Location, query: &str, _: bool, limit: usize) -> Vec<Location> {
        let Some(at) = remote(scope) else {
            return Vec::new();
        };
        if query.trim().is_empty() || !self.capabilities(scope).search {
            return Vec::new();
        }
        let asked = (at.mount.clone(), query.to_string());
        if let Some(found) = self.asked.found.lock().get(&asked) {
            return found.iter().take(limit).cloned().collect();
        }
        if self.asked.searches.lock().insert(asked.clone()) {
            let (registry, state) = (self.registry.clone(), self.asked.clone());
            let generation = self.asked.generation(&at.mount);
            std::thread::spawn(move || {
                let (mount, query) = &asked;
                let found = registry
                    .search(mount, query, u32::try_from(limit).unwrap_or(u32::MAX))
                    .unwrap_or_else(|failure| {
                        tracing::debug!(%failure, "A mounted source could not search");
                        Vec::new()
                    })
                    .into_iter()
                    .map(|entry| Location::Remote(RemoteLocation::new(mount, entry.key)))
                    .collect();
                if state.generation(mount) == generation {
                    state.found.lock().insert(asked.clone(), found);
                }
                state.searches.lock().remove(&asked);
                let _ = Self::searched().send(());
            });
        }
        Vec::new()
    }

    fn search_is_partial(&self, _: &Location, _: bool) -> bool {
        false
    }

    fn search_changes(&self) -> broadcast::Receiver<()> {
        Self::searched().subscribe()
    }

    fn refresh(&self, location: &Location) {
        let Some(at) = remote(location) else {
            return;
        };
        self.registry.forget_failure(&at.mount);
        // A row in the tree is reloaded with everything listed around it;
        // a document on screen, with its own text.
        if self.kind(location).is_some_and(ItemKind::is_container) {
            self.registry.forget_listings(&at.mount);
        }
        if let Some(key) = self.key_of(at) {
            self.registry.forget_document(&key);
        }
        self.asked.forget_found(&at.mount);
    }
}

#[cfg(test)]
mod tests;
