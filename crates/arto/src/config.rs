//! The live configuration of the running app.
//!
//! The types and the on-disk format live in `arto-config`; this module holds
//! the single loaded instance every window reads and the channel that tells
//! them when it changed.

pub use arto_config::*;

use crate::watcher::FILE_WATCHER;
use parking_lot::RwLock;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;
use tokio::sync::broadcast;

/// Global configuration instance.
///
/// A configuration that cannot be read or parsed is reported once and
/// replaced by the defaults, so a typo in `config.json` never keeps the app
/// from starting. The fallback carries the default keybinding preset;
/// `Config::default()` alone has none, which would leave the app without
/// shortcuts.
pub static CONFIG: LazyLock<RwLock<Config>> = LazyLock::new(|| {
    let config = Config::load().unwrap_or_else(|error| {
        tracing::warn!(%error, "Falling back to the default configuration");
        Config::default_with_keybindings()
    });
    RwLock::new(config)
});

/// Broadcast channel to notify all windows when config changes.
/// Subscribers call `.subscribe()` to get a receiver.
pub static CONFIG_CHANGED_BROADCAST: LazyLock<broadcast::Sender<()>> =
    LazyLock::new(|| broadcast::channel(16).0);

/// Broadcast channel to notify all windows when the reader's stylesheet
/// changes on disk. Apart from the configuration's, because neither is a
/// reason to read the other again.
pub static USER_STYLESHEET_CHANGED_BROADCAST: LazyLock<broadcast::Sender<()>> =
    LazyLock::new(|| broadcast::channel(16).0);

/// How many times the reader's stylesheet has changed since launch. A
/// window's head names the revision it was written with, so a window that
/// started listening late can tell whether it missed one.
static USER_STYLESHEET_REVISION: AtomicU64 = AtomicU64::new(0);

pub fn user_stylesheet_revision() -> u64 {
    USER_STYLESHEET_REVISION.load(Ordering::SeqCst)
}

/// Advanced before it is told, so that whoever hears of the change reads the
/// revision it belongs to.
fn user_stylesheet_changed() {
    USER_STYLESHEET_REVISION.fetch_add(1, Ordering::SeqCst);
    USER_STYLESHEET_CHANGED_BROADCAST.send(()).ok();
}

/// Read `config.json` and `keys.toml` again whenever one of them changes on
/// disk, and tell every window when that changed the configuration; and tell
/// every window when `custom.css` changes, comes or goes.
///
/// Some settings — lenses among them — have no place in the preferences
/// window and are only ever written by hand, so an edit made in another
/// program has to reach the running app as one made in the preferences
/// does. The files are watched where they really are, so a configuration
/// kept elsewhere and linked into place is still seen.
///
/// Their directories are watched rather than the files: an editor saving by
/// renaming a new file into place would leave a watch on the old one behind,
/// and on a first launch there is no file yet to watch.
pub fn watch_config_files() {
    // On a first launch nothing has been saved yet, and a directory that
    // does not exist can be neither resolved nor watched; made here, the
    // files the first save writes into it are seen like any later edit.
    if let Some(directory) = Config::path().parent() {
        if let Err(error) = std::fs::create_dir_all(directory) {
            tracing::warn!(%error, ?directory, "config directory could not be made");
        }
    }
    let watched = WatchedFiles::new(
        [Config::path(), Config::keys_path(), Config::mappings_path()],
        Config::custom_css_path(),
    );

    for directory in watched.directories() {
        let watched = watched.clone();
        std::thread::spawn(move || {
            let mut changes = match FILE_WATCHER.watch_directory_non_recursive(&directory) {
                Ok(changes) => changes,
                Err(error) => {
                    tracing::warn!(%error, ?directory, "config directory is not watched");
                    return;
                }
            };
            // The app keeps its own files beside the configuration, and
            // writes them far more often than anyone edits it.
            while let Some(changed) = changes.blocking_recv() {
                if is_touched(&watched.config, &changed) {
                    reload();
                }
                if is_touched(&watched.stylesheet, &changed) {
                    user_stylesheet_changed();
                }
            }
        });
    }
}

/// The files of the configuration directory that the running app follows,
/// each named as the watcher will name it.
#[derive(Debug, Clone)]
struct WatchedFiles {
    config: Vec<PathBuf>,
    stylesheet: Vec<PathBuf>,
}

impl WatchedFiles {
    fn new(config: [PathBuf; 3], stylesheet: PathBuf) -> Self {
        Self {
            config: config.iter().map(|path| real_path(path)).collect(),
            // Where it is looked for as well as where it leads: the file may
            // not be there yet, and a link to it can be replaced or removed.
            stylesheet: vec![in_real_directory(&stylesheet), real_path(&stylesheet)],
        }
    }

    fn directories(&self) -> HashSet<PathBuf> {
        self.config
            .iter()
            .chain(&self.stylesheet)
            .filter_map(|file| file.parent().map(Path::to_path_buf))
            .collect()
    }
}

/// Where `path` really is, or would be once there is a file there.
fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| in_real_directory(path))
}

/// `path` with its directory resolved and its name kept.
fn in_real_directory(path: &Path) -> PathBuf {
    path.parent()
        .zip(path.file_name())
        .and_then(|(directory, name)| Some(std::fs::canonicalize(directory).ok()?.join(name)))
        .unwrap_or_else(|| path.to_path_buf())
}

fn is_touched(files: &[PathBuf], changed: &[PathBuf]) -> bool {
    changed.iter().any(|path| files.contains(path))
}

fn reload() {
    let changed = {
        let mut current = CONFIG.write();
        match replacement(&current, Config::load()) {
            Some(loaded) => {
                *current = loaded;
                true
            }
            None => false,
        }
    };
    if changed {
        tracing::info!("configuration reloaded from disk");
        CONFIG_CHANGED_BROADCAST.send(()).ok();
    }
}

/// What the configuration becomes after `loaded` was read from disk: the
/// new one when it differs, nothing when it is the same — the file the
/// preferences window just wrote — or could not be read.
///
/// An unreadable file keeps the configuration the app is running with
/// rather than falling back to the defaults as start-up does: it is most
/// likely half-way through an edit, and dropping every setting until the
/// next save would be worse than waiting for it.
fn replacement(current: &Config, loaded: Result<Config, ConfigError>) -> Option<Config> {
    match loaded {
        Ok(loaded) => (loaded != *current).then_some(loaded),
        Err(error) => {
            tracing::warn!(%error, "configuration not reloaded; keeping the configuration in use");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The watched files of a configuration directory at `directory`.
    fn watched_in(directory: &Path) -> WatchedFiles {
        WatchedFiles::new(
            [
                directory.join("config.json"),
                directory.join("keys.toml"),
                directory.join("mappings.json"),
            ],
            directory.join("custom.css"),
        )
    }

    #[test]
    fn the_stylesheet_and_the_configuration_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let watched = watched_in(dir.path());
        let real = dir.path().canonicalize().unwrap();

        let stylesheet = [real.join("custom.css")];
        assert!(is_touched(&watched.stylesheet, &stylesheet));
        assert!(!is_touched(&watched.config, &stylesheet));

        let config = [real.join("config.json")];
        assert!(is_touched(&watched.config, &config));
        assert!(!is_touched(&watched.stylesheet, &config));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_stylesheet_is_watched_at_the_link_and_where_it_leads() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("reading.css");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("custom.css")).unwrap();

        let watched = watched_in(dir.path());

        let link = dir.path().canonicalize().unwrap().join("custom.css");
        assert!(is_touched(&watched.stylesheet, &[link]));
        assert!(is_touched(
            &watched.stylesheet,
            &[target.canonicalize().unwrap()]
        ));
    }

    #[tokio::test]
    async fn a_change_advances_the_revision_before_it_is_told() {
        let mut changes = USER_STYLESHEET_CHANGED_BROADCAST.subscribe();
        let before = user_stylesheet_revision();

        user_stylesheet_changed();

        assert_eq!(changes.recv().await, Ok(()));
        assert!(user_stylesheet_revision() > before);
    }

    /// Against the real watcher, which names what changed the way the
    /// directory it was given is spelled: on Windows a resolved path is
    /// spelled differently from the one asked with, and a stylesheet that
    /// did not exist at launch cannot be resolved itself.
    #[tokio::test]
    async fn a_stylesheet_that_did_not_exist_at_launch_is_seen_however_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        // As on a launch after the preferences were saved once.
        std::fs::write(dir.path().join("config.json"), "{}").unwrap();
        let watched = watched_in(dir.path());
        // One directory under one spelling, watched once.
        let directories = watched.directories();
        assert_eq!(directories.len(), 1, "{directories:?}");
        let mut changes = FILE_WATCHER
            .watch_directory_non_recursive(directories.into_iter().next().unwrap())
            .unwrap();
        FILE_WATCHER.settled().await;
        let path = dir.path().join("custom.css");
        let draft = dir.path().join("custom.css.tmp");

        let mut seen = async |change: &str| {
            let told = tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(changed) = changes.recv().await {
                    if is_touched(&watched.stylesheet, &changed) {
                        return true;
                    }
                }
                false
            })
            .await;
            assert_eq!(told, Ok(true), "{change} was not seen");
        };

        std::fs::write(&path, "a {}").unwrap();
        seen("creating").await;
        std::fs::write(&path, "b {}").unwrap();
        seen("saving").await;
        std::fs::write(&draft, "c {}").unwrap();
        std::fs::rename(&draft, &path).unwrap();
        seen("renaming into place").await;
        std::fs::remove_file(&path).unwrap();
        seen("removing").await;
    }

    /// A dotfile manager replaces the link rather than editing what it
    /// points to. Where the new target is, however, is not watched: edits
    /// there are seen once Arto starts with the link in place.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_pointed_elsewhere_while_running_is_seen_but_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let old_target = elsewhere.path().join("old.css");
        let new_target = elsewhere.path().join("new.css");
        std::fs::write(&old_target, "a {}").unwrap();
        std::fs::write(&new_target, "b {}").unwrap();
        let link = dir.path().join("custom.css");
        std::os::unix::fs::symlink(&old_target, &link).unwrap();
        let watched = watched_in(dir.path());
        let mut changes = FILE_WATCHER
            .watch_directory_non_recursive(dir.path().canonicalize().unwrap())
            .unwrap();
        FILE_WATCHER.settled().await;

        let draft = dir.path().join("custom.css.tmp");
        std::os::unix::fs::symlink(&new_target, &draft).unwrap();
        std::fs::rename(&draft, &link).unwrap();

        let told = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(changed) = changes.recv().await {
                if is_touched(&watched.stylesheet, &changed) {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(told, Ok(true), "repointing the link was not seen");
        assert!(!is_touched(
            &watched.stylesheet,
            &[new_target.canonicalize().unwrap()]
        ));
    }

    #[test]
    fn only_a_change_to_a_config_file_is_read_again() {
        let files = vec![
            PathBuf::from("/c/config.json"),
            PathBuf::from("/c/keys.toml"),
        ];

        assert!(is_touched(
            &files,
            &[
                PathBuf::from("/c/state.json"),
                PathBuf::from("/c/keys.toml")
            ]
        ));
        assert!(!is_touched(
            &files,
            &[PathBuf::from("/c/state.json"), PathBuf::from("/c")]
        ));
    }

    #[test]
    fn a_changed_configuration_replaces_the_one_in_use() {
        let current = Config::default_with_keybindings();
        let mut loaded = current.clone();
        loaded.zoom.default_zoom_level = 1.5;

        assert_eq!(replacement(&current, Ok(loaded.clone())), Some(loaded));
    }

    #[test]
    fn the_same_configuration_changes_nothing() {
        let current = Config::default_with_keybindings();

        assert_eq!(replacement(&current, Ok(current.clone())), None);
    }

    #[test]
    fn an_unreadable_file_keeps_the_configuration_in_use() {
        let current = Config::default_with_keybindings();
        let error = ConfigError::Parse {
            path: PathBuf::from("config.json"),
            source: serde_json::from_str::<Config>("{").unwrap_err(),
        };

        assert_eq!(replacement(&current, Err(error)), None);
    }
}
