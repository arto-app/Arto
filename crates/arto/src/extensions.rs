//! The extensions the reader added in Preferences.
//!
//! Finding and installing are only ever asked for by the reader: nothing here
//! runs at launch or on a timer.

use crate::utils::data_store::app_data_file;
use arto_extension::{Error, Http, Installed, Kind, Offer, Releases, Store};
use rust_i18n::t;
use std::future::Future;
use std::sync::LazyLock;
use tokio::sync::broadcast;

static STORE: LazyLock<Store> = LazyLock::new(|| Store::new(app_data_file("extensions")));

pub(crate) fn store() -> &'static Store {
    &STORE
}

/// Where to get the extension that takes the place of a driver Arto used to
/// include, for a configuration written while it did.
pub(crate) fn successor(driver: &str) -> Option<&'static str> {
    (driver == "slite").then_some("arto-app/arto-driver-slite")
}

static CHANGED: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(16).0);

/// Told whenever an extension was added or removed, for whatever is drawn
/// from what is installed: the sources in the panel.
pub(crate) fn changes() -> broadcast::Receiver<()> {
    CHANGED.subscribe()
}

/// What `repository`, as the reader typed it, offers.
pub(crate) async fn find(repository: String) -> Result<Offer, Error> {
    blocking(move || releases().latest(&repository.parse()?)).await
}

/// What would replace `installed`, if its repository has anything else.
pub(crate) async fn find_update(installed: Installed) -> Result<Option<Offer>, Error> {
    blocking(move || {
        let offer = releases().latest(&installed.repository)?;
        update_of(&installed, offer)
    })
    .await
}

fn update_of(installed: &Installed, offer: Offer) -> Result<Option<Offer>, Error> {
    if offer.manifest.id != installed.manifest.id {
        return Err(Error::InvalidManifest(format!(
            "id: {:?} instead of {:?}",
            offer.manifest.id, installed.manifest.id
        )));
    }
    Ok(installed.is_replaced_by(&offer).then_some(offer))
}

/// Where the engine the Built-in lenses run on is released.
pub(crate) const ENGINE_REPOSITORY: &str = "arto-app/arto-engine-llama";

/// Install what the reader accepted, and have the sources that use it start
/// again from it. An engine is started once right away, so that what it
/// offers, or why it cannot run here, is known before a lens asks for it.
pub(crate) async fn install(offer: Offer) -> Result<Installed, Error> {
    finishing(async move {
        let installed = blocking(move || {
            let installed = store().install(&offer, &releases())?;
            sources_follow(&installed.manifest.id);
            store().sweep(&installed.manifest.id);
            Ok(installed)
        })
        .await?;
        if installed.manifest.kind == Kind::Engine {
            crate::builtin::engine::manager().probe(&installed).await;
            return Ok(store().get(&installed.manifest.id).unwrap_or(installed));
        }
        Ok(installed)
    })
    .await
}

/// Remove the extension alone: the sources that use it and their secrets are
/// the reader's, and work again once it is added back. An engine running
/// from it is stopped.
pub(crate) async fn remove(id: String) -> Result<(), Error> {
    finishing(async move {
        blocking(move || {
            store().remove(&id)?;
            sources_follow(&id);
            store().sweep(&id);
            Ok(())
        })
        .await?;
        crate::builtin::engine::manager().stop_if_replaced().await;
        Ok(())
    })
    .await
}

/// Run `work` to its end whether or not the caller waits for it: the pane
/// that asked may close halfway, and the engine must still follow the store.
async fn finishing<T: Send + 'static>(
    work: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    tokio::spawn(work)
        .await
        .unwrap_or_else(|error| Err(Error::Storage(error.to_string())))
}

fn releases() -> Releases<Http> {
    Releases::on_github(Http::secure())
}

/// Have the sources that use `id` start again from what is installed now,
/// and the panel show them, or stop showing them, accordingly.
fn sources_follow(id: &str) {
    for mount in crate::mounts::configured() {
        if mount.driver.as_deref() == Some(id) {
            crate::mounts::MOUNTS.restart(&mount.id);
        }
    }
    let _ = CHANGED.send(());
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(Error::Storage(error.to_string())))
}

pub(crate) fn reader_message(error: &Error) -> String {
    match error {
        Error::InvalidRepository(_) => t!("extensions.errors.repository"),
        Error::NotFound(repository) => {
            t!("extensions.errors.not_found", repository = repository)
        }
        Error::Moved { from, to } => t!("extensions.errors.moved", from = from, to = to),
        Error::Unreachable(error) => t!("extensions.errors.unreachable", error = error),
        Error::InvalidManifest(error) => t!("extensions.errors.manifest", error = error),
        Error::Unsupported => t!("extensions.errors.unsupported"),
        Error::NotForThisSystem => t!("extensions.errors.system"),
        Error::TooLarge => t!("extensions.errors.too_large"),
        Error::Corrupt => t!("extensions.errors.corrupt"),
        Error::InstalledFromElsewhere { id, repository } => {
            t!(
                "extensions.errors.elsewhere",
                id = id,
                repository = repository
            )
        }
        Error::Storage(error) => t!("extensions.errors.storage", error = error),
    }
    .into_owned()
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use arto_extension::{Kind, Transport};
    use sha2::{Digest, Sha256};
    use std::io::Read;

    const HOST: &str = "https://releases.example";

    /// A host with one release, of an extension `id` whose program is
    /// `program`.
    struct Host {
        repository: String,
        manifest: String,
        program: Vec<u8>,
    }

    impl Transport for Host {
        fn locate(&self, _: &str) -> Result<Option<String>, Error> {
            Ok(Some(format!("{HOST}/{}/releases/tag/v1", self.repository)))
        }

        fn open(&self, url: &str) -> Result<Option<Box<dyn Read>>, Error> {
            let bytes = if url.ends_with("/arto-extension.json") {
                self.manifest.clone().into_bytes()
            } else {
                self.program.clone()
            };
            Ok(Some(Box::new(std::io::Cursor::new(bytes))))
        }
    }

    pub(crate) fn offer(id: &str, secret: bool, program: &[u8]) -> Offer {
        host(Kind::Driver, id, secret, program)
            .latest(&repository(Kind::Driver, id).parse().unwrap())
            .unwrap()
    }

    pub(crate) fn install(store: &Store, id: &str, secret: bool, program: &[u8]) -> Installed {
        store
            .install(
                &offer(id, secret, program),
                &host(Kind::Driver, id, secret, program),
            )
            .unwrap()
    }

    /// An engine `id` whose program is `program`, installed in `store`.
    pub(crate) fn install_engine(store: &Store, id: &str, program: &[u8]) -> Installed {
        let host = host(Kind::Engine, id, false, program);
        let offer = host
            .latest(&repository(Kind::Engine, id).parse().unwrap())
            .unwrap();
        store.install(&offer, &host).unwrap()
    }

    fn repository(kind: Kind, id: &str) -> String {
        match kind {
            Kind::Driver => format!("acme/arto-driver-{id}"),
            Kind::Engine => format!("acme/arto-engine-{id}"),
        }
    }

    fn host(kind: Kind, id: &str, secret: bool, program: &[u8]) -> Releases<Host> {
        let sha256: String = Sha256::digest(program)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let (kind_name, description) = match kind {
            Kind::Driver => ("driver", format!("Read {id}")),
            Kind::Engine => ("engine", format!("Run models on {id}")),
        };
        let mut manifest = serde_json::json!({
            "manifestVersion": 2,
            "kind": kind_name,
            "id": id,
            "name": id.to_uppercase(),
            "version": "1.0.0",
            "description": description,
            "protocolVersion": 1,
            "executables": {
                arto_extension::current_target(): {"asset": "driver", "sha256": sha256}
            }
        });
        if secret {
            manifest["secret"] = serde_json::json!({
                "setting": "token",
                "label": {"en": "Access token"},
                "hint": {"en": "Ask your administrator."}
            });
        }
        Releases::on(
            HOST,
            Host {
                repository: repository(kind, id),
                manifest: manifest.to_string(),
                program: program.to_vec(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_offered_only_when_the_release_differs_and_is_the_same_extension() {
        let dir = tempfile::tempdir().unwrap();
        let installed = fake::install(&Store::new(dir.path()), "wiki", false, b"one");
        let update = |offer| update_of(&installed, offer);

        assert_eq!(update(fake::offer("wiki", false, b"one")), Ok(None));
        let newer = fake::offer("wiki", false, b"two");
        assert_eq!(update(newer.clone()), Ok(Some(newer)));
        assert!(update(fake::offer("other", false, b"two")).is_err());
    }

    #[tokio::test]
    async fn what_was_begun_is_finished_when_the_one_who_asked_stops_waiting() {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let asked = finishing({
            let done = done.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                done.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            }
        });
        // The caller gives up before the work is done.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), asked)
                .await
                .is_err()
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(done.load(std::sync::atomic::Ordering::Acquire));
    }
}
