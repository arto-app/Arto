//! The mounted sources: documents a driver brings in from somewhere other
//! than the disk (see `docs/spec/drivers.md`).
//!
//! One registry serves every window. A mount's driver is started the first
//! time anything of the source is asked for, and what it answers is kept in
//! memory until it says otherwise, so the panel and the page can be drawn
//! again without crossing to the driver each time. The titles it gives are
//! also kept on disk, so the history and the stars can name a document of a
//! source that has not been asked anything yet in this session.

mod process;
mod registry;

pub use registry::*;

use crate::config::{usable_mounts, CONFIG, CONFIG_CHANGED_BROADCAST};
use crate::utils::data_store::{app_data_file, JsonFile, Shared};
use arto_driver::{ClientError, Entry, EntryKind, ReadResult};
use arto_types::{Location, RemoteLocation};
use rust_i18n::t;
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

/// The titles drivers gave, by document.
pub type Titles = BTreeMap<Location, String>;

/// Why a mounted source could not answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// The reader has to sign in first; the driver says how.
    #[error("{0}")]
    SignInRequired(String),
    /// Nothing is under the key any more.
    #[error("{0}")]
    NotFound(String),
    /// The driver refused, in words for the reader.
    #[error("{0}")]
    Refused(String),
    /// The driver's program could not be started.
    #[error("the driver could not be started: {0}")]
    NotStarted(String),
    /// The driver went away, stopped answering, or answered nonsense.
    #[error("{0}")]
    Unreachable(String),
    /// No usable mount has this id.
    #[error("no such mount is configured")]
    Unknown,
}

impl Failure {
    pub fn is_sign_in_required(&self) -> bool {
        matches!(self, Self::SignInRequired(_))
    }
}

/// What to tell the reader about `failure`. A driver's own message is
/// written for the reader and shown as it is.
pub fn reader_message(failure: &Failure) -> String {
    match failure {
        Failure::SignInRequired(message)
        | Failure::NotFound(message)
        | Failure::Refused(message) => message.clone(),
        Failure::NotStarted(error) => t!("mounts.not_started", error = error).into_owned(),
        Failure::Unreachable(_) => t!("mounts.unreachable").into_owned(),
        Failure::Unknown => t!("mounts.unknown").into_owned(),
    }
}

impl From<&ClientError> for Failure {
    fn from(error: &ClientError) -> Self {
        match error {
            ClientError::Refused(refusal) if error.is_sign_in_required() => {
                Self::SignInRequired(refusal.message.clone())
            }
            ClientError::Refused(refusal) if error.is_not_found() => {
                Self::NotFound(refusal.message.clone())
            }
            ClientError::Refused(refusal) => Self::Refused(refusal.message.clone()),
            other => Self::Unreachable(other.to_string()),
        }
    }
}

/// What a driver said may be out of date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceChange {
    pub mount: String,
    /// The keys whose answers may be stale; empty means any of them.
    pub keys: Vec<String>,
}

impl SourceChange {
    /// Whether what was answered for `at` may be out of date.
    pub fn touches(&self, at: &RemoteLocation) -> bool {
        self.mount == at.mount && (self.keys.is_empty() || self.keys.contains(&at.key))
    }
}

/// The registry every window shares, serving the mounts the configuration
/// holds and following it as it changes.
pub static MOUNTS: LazyLock<Registry> = LazyLock::new(|| {
    let titles = Shared::load(
        JsonFile::<Titles>::at(app_data_file("mount-titles.json")).discarded_when(Titles::is_empty),
    );
    let registry = Registry::new(process::ProcessConnector, titles);
    registry.configure(&configured());
    registry
});

/// The mounts the configuration holds that can be served, in its order.
/// A mount with a mistake in it is left out and logged.
pub fn configured() -> Vec<crate::config::Mount> {
    let config = CONFIG.read();
    let (usable, errors) = usable_mounts(&config.mounts);
    for error in errors {
        tracing::warn!(%error, "mount left out");
    }
    usable.into_iter().cloned().collect()
}

/// Follow the configuration: start serving mounts added to it, stop those
/// taken out of it.
pub fn follow_configuration() {
    std::thread::spawn(|| {
        let mut changes = CONFIG_CHANGED_BROADCAST.subscribe();
        while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =
            changes.blocking_recv()
        {
            MOUNTS.configure(&configured());
        }
    });
}

/// Stop every driver, as the app exits.
pub fn stop_all() {
    // Nothing was ever mounted if the registry was never made; making it
    // now would only start reading the titles file.
    if LazyLock::get(&MOUNTS).is_some() {
        MOUNTS.stop_all();
    }
}

/// What the panel calls `mount`: its label, or its id if it is not
/// configured any more.
pub fn label(mount: &str) -> String {
    CONFIG
        .read()
        .mounts
        .iter()
        .find(|configured| configured.id == mount)
        .map_or_else(|| mount.to_string(), |configured| configured.label.clone())
}

/// The title a driver gave `location`; `None` for a file, or a document no
/// driver has named yet.
pub fn title(location: &Location) -> Option<String> {
    match location {
        Location::Local(_) => None,
        Location::Remote(_) => MOUNTS.title(location),
    }
}

/// Where the source itself shows `location`, if its driver said.
pub fn url(location: &Location) -> Option<String> {
    match location {
        Location::Local(_) => None,
        Location::Remote(_) => MOUNTS.url(location),
    }
}

/// The row a mount heads the panel with, whatever its driver calls the top
/// of its source: its key is not known until the driver has started, and
/// the row is drawn — and opened — before that.
pub fn mount_row(mount: &str) -> Location {
    Location::Remote(RemoteLocation::new(mount, ""))
}

/// The top of `mount`'s source, once its driver has said.
pub fn root_entry(mount: &str) -> Option<Entry> {
    match MOUNTS.status(mount)? {
        MountStatus::Ready(root) => Some(root),
        MountStatus::Idle | MountStatus::Starting | MountStatus::Failed(_) => None,
    }
}

/// The key of the top of `mount`'s source, once its driver has said.
pub fn root_key(mount: &str) -> Option<String> {
    root_entry(mount).map(|root| root.key)
}

/// What the mount's own row is: a folder, which starts the driver when it
/// is opened, until the driver has said what the top of its source is —
/// then that, as any other row is what its entry says.
pub fn root_row_kind(root: Option<&Entry>) -> EntryKind {
    root.map_or(EntryKind::Container, |root| root.kind)
}

/// The entries under `at` as last listed, without asking its driver.
pub fn cached_children(at: &RemoteLocation) -> Option<Vec<Entry>> {
    MOUNTS.cached_children(at)
}

/// The panel row above `at`: the one whose listing it was seen in, or the
/// mount's own row for an entry at the top of the source.
pub fn parent_row(at: &RemoteLocation) -> Option<Location> {
    let parent = MOUNTS.parent(at)?;
    if root_key(&at.mount).as_ref() == Some(&parent.key) {
        return Some(mount_row(&at.mount));
    }
    Some(Location::Remote(parent))
}

/// Drop what was kept of the document at `location`, so the next read asks
/// its driver again. A file is read afresh every time anyway.
pub fn forget(location: &Location) {
    match location {
        Location::Local(_) => {}
        Location::Remote(at) => MOUNTS.forget_document(at),
    }
}

/// What tells one definition of a mount from another, for drawing: the
/// same while the configuration leaves it alone, different once anything
/// about it changes, as the registry then starts its driver afresh.
pub fn drawing_key(mount: &crate::config::Mount) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(mount)
        .unwrap_or_default()
        .hash(&mut hasher);
    format!("{}-{:016x}", mount.id, hasher.finish())
}

/// The keys above `at` the panel has seen, nearest first.
pub fn ancestors(at: &RemoteLocation) -> Vec<RemoteLocation> {
    MOUNTS.ancestors(at)
}

/// `mount`'s id as a value that lives as long as the app, so a row of the
/// panel can carry it and still be `Copy`. The ids are the configuration's,
/// so there are only ever a handful.
pub fn intern(mount: &str) -> &'static str {
    static IDS: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);
    let mut ids = IDS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(id) = ids.get(mount) {
        return id;
    }
    let id: &'static str = Box::leak(mount.to_string().into_boxed_str());
    ids.insert(id);
    id
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce(&'static Registry) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(move || work(&MOUNTS))
        .await
        .unwrap_or_else(|error| Err(Failure::Unreachable(error.to_string())))
}

/// The top of `mount`'s source, starting its driver if need be.
pub async fn root(mount: String) -> Result<Entry, Failure> {
    blocking(move |registry| registry.root(&mount)).await
}

pub async fn children(at: RemoteLocation) -> Result<Vec<Entry>, Failure> {
    blocking(move |registry| registry.children(&at)).await
}

pub async fn read(at: RemoteLocation) -> Result<ReadResult, Failure> {
    blocking(move |registry| registry.read(&at)).await
}

/// Where a link written in `from` leads, or `None` when it leads nowhere
/// the source knows — or the source could not say.
pub async fn resolve(from: RemoteLocation, target: String) -> Option<Location> {
    blocking(move |registry| registry.resolve(&from, &target))
        .await
        .unwrap_or_else(|failure| {
            tracing::debug!(%failure, "A link in a mounted document was not resolved");
            None
        })
}

#[cfg(test)]
mod tests;
