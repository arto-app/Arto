//! The mounted sources' drivers: started when first needed, asked from a
//! registry every window shares, and stopped when Arto quits (see
//! `docs/spec/drivers.md`). What the reader sees of a mounted source goes
//! through [`crate::sources`], whose mount source asks this registry.
//!
//! What a driver answers is kept in memory until it says otherwise, so the
//! panel and the page can be drawn again without crossing to the driver
//! each time. The titles it gives are also kept on disk, so the history and
//! the stars can name a document of a source not asked anything yet in this
//! session.

mod process;
pub(crate) use process::ProcessConnector;
mod registry;

pub use registry::*;

use crate::config::{usable_mounts, CONFIG, CONFIG_CHANGED_BROADCAST};
use crate::utils::data_store::{app_data_file, JsonFile, Shared};
use arto_driver::ClientError;
use arto_types::Location;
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
    /// The mount's driver is an extension that is not installed.
    #[error("the extension {0:?} is not installed")]
    NotInstalled(String),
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
        Failure::NotInstalled(id) => t!("mounts.not_installed", id = id).into_owned(),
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

#[cfg(test)]
impl SourceChange {
    /// Whether what was answered for `at` may be out of date.
    pub fn touches(&self, at: &arto_types::RemoteLocation) -> bool {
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

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
