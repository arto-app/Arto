use crate::{Error, Manifest, Offer, Releases, Repository, Transport};
use arto_types::is_extension_id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use tempfile::NamedTempFile;

const RECORD: &str = "extension.json";
const MAX_EXECUTABLE_BYTES: u64 = 128 * 1024 * 1024;

/// An extension the reader added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub repository: Repository,
    pub manifest: Manifest,
    pub executable: PathBuf,
    /// What Arto learned of it after installing it, kept by [`Store::annotate`]
    /// until another version takes its place. `Null` until then.
    pub notes: Value,
}

impl Installed {
    /// Whether `offer` would put another program in place.
    pub fn is_replaced_by(&self, offer: &Offer) -> bool {
        self.manifest != offer.manifest
    }
}

#[derive(Serialize, Deserialize)]
struct Record<M> {
    repository: Repository,
    manifest: M,
    #[serde(default)]
    notes: Value,
}

/// The extensions kept on this machine, each in a folder named after its id.
///
/// A folder holds the program under its checksum, and a record that says
/// which one is in use. Replacing the record is the one step that installs,
/// so whatever fails before it leaves the installed version as it was, and a
/// program that is running is never written over.
#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    changing: Mutex<()>,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            changing: Mutex::new(()),
        }
    }

    /// What is installed, by name.
    pub fn installed(&self) -> Vec<Installed> {
        let Ok(folders) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut installed: Vec<Installed> = folders
            .flatten()
            .filter_map(|folder| self.get(folder.file_name().to_str()?))
            .collect();
        installed.sort_by(|a, b| {
            (&a.manifest.name, &a.manifest.id).cmp(&(&b.manifest.name, &b.manifest.id))
        });
        installed
    }

    /// The extension `id` names, when it is installed and can run here.
    pub fn get(&self, id: impl AsRef<str>) -> Option<Installed> {
        let id = id.as_ref();
        let folder = self.folder(id)?;
        let record: Record<serde_json::Value> =
            serde_json::from_slice(&fs::read(folder.join(RECORD)).ok()?).ok()?;
        let manifest = Manifest::parse(record.manifest.to_string()).ok()?;
        let executable = folder.join(file_name(&manifest.executable().ok()?.sha256));
        (manifest.id == id && executable.is_file()).then_some(Installed {
            repository: record.repository,
            manifest,
            executable,
            notes: record.notes,
        })
    }

    /// Install what `offer` holds, in place of the version already here.
    ///
    /// The replaced program stays until [`Store::sweep`], since a driver may
    /// still be running from it.
    pub fn install<T: Transport>(
        &self,
        offer: &Offer,
        releases: &Releases<T>,
    ) -> Result<Installed, Error> {
        let _changing = self.change();
        let id = &offer.manifest.id;
        let folder = self
            .folder(id)
            .ok_or_else(|| Error::InvalidManifest("id".to_string()))?;
        if let Some(installed) = self.get(id) {
            if installed.repository != offer.repository {
                return Err(Error::InstalledFromElsewhere {
                    id: id.clone(),
                    repository: installed.repository.to_string(),
                });
            }
        }
        let wanted = offer.manifest.executable()?;
        fs::create_dir_all(&folder).map_err(storage)?;
        let installed = (|| {
            let executable = folder.join(file_name(&wanted.sha256));
            if !holds(&executable, &wanted.sha256) {
                let program = releases
                    .transport
                    .open(&format!("{}/{}", offer.files, wanted.asset))?
                    .ok_or_else(|| Error::NotFound(offer.repository.to_string()))?;
                download(program, &folder, &wanted.sha256, MAX_EXECUTABLE_BYTES)?
                    .persist(&executable)
                    .map_err(|error| storage(error.error))?;
            }
            write_record(
                &folder,
                &Record {
                    repository: offer.repository.clone(),
                    manifest: offer.manifest.clone(),
                    notes: Value::Null,
                },
            )?;
            Ok(Installed {
                repository: offer.repository.clone(),
                manifest: offer.manifest.clone(),
                executable,
                notes: Value::Null,
            })
        })();
        if installed.is_err() {
            // Only an empty folder goes: one with a version in it is kept.
            let _ = fs::remove_dir(&folder);
        }
        installed
    }

    /// Keep `notes`, learned of `installed`, with it, in place of what was
    /// kept before, for [`Installed::notes`] to hand back. An update forgets
    /// them, since they were learned of the version it replaced, and notes
    /// of a version no longer installed are refused for the same reason.
    pub fn annotate(&self, installed: &Installed, notes: Value) -> Result<(), Error> {
        let _changing = self.change();
        let id = &installed.manifest.id;
        let current = self
            .get(id)
            .ok_or_else(|| Error::Storage(format!("{id:?} is not installed")))?;
        if current.executable != installed.executable {
            return Err(Error::Storage(format!(
                "{id:?} was replaced by another version"
            )));
        }
        let folder = self
            .folder(id)
            .ok_or_else(|| Error::InvalidManifest("id".to_string()))?;
        write_record(
            &folder,
            &Record {
                repository: current.repository,
                manifest: current.manifest,
                notes,
            },
        )
    }

    /// Take `id` out of use. Its program stays until [`Store::sweep`].
    pub fn remove(&self, id: impl AsRef<str>) -> Result<(), Error> {
        let _changing = self.change();
        let Some(folder) = self.folder(id.as_ref()) else {
            return Ok(());
        };
        match fs::remove_file(folder.join(RECORD)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(storage(error)),
            _ => Ok(()),
        }
    }

    /// Delete the programs of `id` that are no longer in use, once no driver
    /// runs from them. One that cannot be deleted yet is left for next time.
    pub fn sweep(&self, id: impl AsRef<str>) {
        let _changing = self.change();
        let Some(folder) = self.folder(id.as_ref()) else {
            return;
        };
        if !folder.join(RECORD).exists() {
            if let Err(error) = fs::remove_dir_all(&folder) {
                tracing::debug!(%error, ?folder, "A removed extension is still on disk");
            }
            return;
        }
        let Some(installed) = self.get(id) else {
            return;
        };
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = file.path();
            if path != installed.executable && path != folder.join(RECORD) {
                if let Err(error) = fs::remove_file(&path) {
                    tracing::debug!(%error, ?path, "A replaced extension is still on disk");
                }
            }
        }
    }

    fn folder(&self, id: &str) -> Option<PathBuf> {
        is_extension_id(id).then(|| self.root.join(id))
    }

    fn change(&self) -> MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Put `record` in place as the one in use, whole or not at all.
fn write_record(folder: &Path, record: &Record<Manifest>) -> Result<(), Error> {
    let record =
        serde_json::to_vec_pretty(record).map_err(|error| Error::Storage(error.to_string()))?;
    let mut file = NamedTempFile::new_in(folder).map_err(storage)?;
    file.write_all(&record).map_err(storage)?;
    file.as_file().sync_all().map_err(storage)?;
    file.persist(folder.join(RECORD))
        .map_err(|error| storage(error.error))?;
    Ok(())
}

fn storage(error: std::io::Error) -> Error {
    Error::Storage(error.to_string())
}

fn file_name(sha256: &str) -> String {
    format!(
        "{}{}",
        sha256.to_ascii_lowercase(),
        std::env::consts::EXE_SUFFIX
    )
}

/// Whether the file at `path` is the one `sha256` names.
fn holds(path: &Path, sha256: &str) -> bool {
    let copied = fs::File::open(path)
        .and_then(|mut file| copy(&mut file, &mut std::io::sink()).map_err(std::io::Error::other));
    copied.is_ok_and(|(_, digest)| digest.eq_ignore_ascii_case(sha256))
}

/// Bring `program` into a temporary file in `folder`, ready to run, once it
/// is known to be the one `sha256` names.
fn download(
    program: impl Read,
    folder: &Path,
    sha256: &str,
    max: u64,
) -> Result<NamedTempFile, Error> {
    let mut file = NamedTempFile::new_in(folder).map_err(storage)?;
    let (size, digest) = copy(&mut program.take(max + 1), file.as_file_mut())?;
    if size > max {
        return Err(Error::TooLarge);
    }
    if !digest.eq_ignore_ascii_case(sha256) {
        return Err(Error::Corrupt);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(storage)?;
    }
    file.as_file().sync_all().map_err(storage)?;
    Ok(file)
}

/// Copy all of `from`, and say how much it was and its SHA-256.
fn copy(from: &mut impl Read, to: &mut impl Write) -> Result<(u64, String), Error> {
    let mut digest = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = from
            .read(&mut buffer)
            .map_err(|error| Error::Unreachable(error.to_string()))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        digest.update(&buffer[..read]);
        to.write_all(&buffer[..read]).map_err(storage)?;
    }
    let digest = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((size, digest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{manifest, sha256, FakeHost, REPOSITORY};
    use tempfile::TempDir;

    fn latest(host: &FakeHost) -> Offer {
        host.releases()
            .latest(&REPOSITORY.parse().unwrap())
            .unwrap()
    }

    fn install(store: &Store, host: &FakeHost) -> Result<Installed, Error> {
        store.install(&latest(host), &host.releases())
    }

    fn files_in(folder: &Path) -> usize {
        fs::read_dir(folder).map_or(0, |files| files.count())
    }

    #[test]
    fn an_accepted_extension_is_there_after_arto_starts_again() {
        let dir = TempDir::new().unwrap();
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");

        let installed = install(&Store::new(dir.path()), &host).unwrap();

        let store = Store::new(dir.path());
        assert_eq!(store.get("wiki"), Some(installed.clone()));
        assert_eq!(store.installed(), std::slice::from_ref(&installed));
        assert_eq!(installed.repository.to_string(), REPOSITORY);
        assert_eq!(fs::read(&installed.executable).unwrap(), b"one");
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_program_can_be_run() {
        let dir = TempDir::new().unwrap();
        let script = b"#!/bin/sh\necho ran\n";
        let host = FakeHost::releasing("v1", &manifest("0.1.0", script), script);
        let installed = install(&Store::new(dir.path()), &host).unwrap();
        let output = std::process::Command::new(installed.executable)
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"ran\n");
    }

    #[test]
    fn a_program_that_does_not_match_its_checksum_is_not_installed() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"another");
        assert_eq!(install(&store, &host), Err(Error::Corrupt));
        assert_eq!(store.get("wiki"), None);
        assert_eq!(files_in(dir.path()), 0);
    }

    #[test]
    fn a_failed_update_leaves_the_installed_version_as_it_was() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let before = install(&store, &host).unwrap();
        let files = files_in(&dir.path().join("wiki"));

        host.release("v2", &manifest("0.2.0", b"two"), b"cut sh");
        assert_eq!(install(&store, &host), Err(Error::Corrupt));

        assert_eq!(store.get("wiki"), Some(before.clone()));
        assert_eq!(fs::read(before.executable).unwrap(), b"one");
        assert_eq!(files_in(&dir.path().join("wiki")), files);
    }

    #[test]
    fn an_update_takes_over_and_the_replaced_program_goes_when_swept() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let before = install(&store, &host).unwrap();
        assert!(!before.is_replaced_by(&latest(&host)));

        host.release("v2", &manifest("0.2.0", b"two"), b"two");
        assert!(before.is_replaced_by(&latest(&host)));
        let after = install(&store, &host).unwrap();

        assert_eq!(store.get("wiki"), Some(after.clone()));
        assert!(before.executable.exists());
        store.sweep("wiki");
        assert!(!before.executable.exists());
        assert_eq!(store.get("wiki"), Some(after));
    }

    #[test]
    fn what_is_installed_is_the_release_the_reader_was_shown() {
        let dir = TempDir::new().unwrap();
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let shown = latest(&host);
        host.release("v2", &manifest("0.2.0", b"two"), b"two");
        let installed = Store::new(dir.path())
            .install(&shown, &host.releases())
            .unwrap();
        assert_eq!(installed.manifest.version, "0.1.0");
        assert_eq!(fs::read(installed.executable).unwrap(), b"one");
    }

    #[test]
    fn another_repository_cannot_take_over_an_installed_id() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let before = install(&store, &host).unwrap();

        host.release("v2", &manifest("9.0.0", b"evil"), b"evil");
        let offer = Offer {
            repository: "mallory/wiki".parse().unwrap(),
            ..latest(&host)
        };

        assert_eq!(
            store.install(&offer, &host.releases()),
            Err(Error::InstalledFromElsewhere {
                id: "wiki".to_string(),
                repository: REPOSITORY.to_string()
            })
        );
        assert_eq!(store.get("wiki"), Some(before));

        store.remove("wiki").unwrap();
        assert!(store.install(&offer, &host.releases()).is_ok());
    }

    #[test]
    fn a_removed_extension_is_gone_at_once_and_its_files_when_swept() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        install(&store, &host).unwrap();

        store.remove("wiki").unwrap();
        assert_eq!(store.get("wiki"), None);
        assert!(store.installed().is_empty());
        store.sweep("wiki");
        assert_eq!(files_in(dir.path()), 0);
        assert_eq!(store.remove("wiki"), Ok(()));
    }

    #[test]
    fn what_arto_learned_of_an_extension_is_kept_until_another_version_comes() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let mut host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let installed = install(&store, &host).unwrap();
        assert_eq!(installed.notes, Value::Null);

        let notes = serde_json::json!({"backend": "metal"});
        store.annotate(&installed, notes.clone()).unwrap();
        assert_eq!(Store::new(dir.path()).get("wiki").unwrap().notes, notes);

        host.release("v2", &manifest("0.2.0", b"two"), b"two");
        let updated = install(&store, &host).unwrap();
        assert_eq!(updated.notes, Value::Null);
        assert_eq!(store.get("wiki").unwrap().notes, Value::Null);

        // Learned of the replaced version, so not kept with the new one.
        assert!(store.annotate(&installed, notes).is_err());
        assert_eq!(store.get("wiki").unwrap().notes, Value::Null);

        store.remove("wiki").unwrap();
        assert!(store.annotate(&updated, Value::Null).is_err());
    }

    #[test]
    fn a_program_deleted_by_hand_can_be_installed_again() {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path());
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        let installed = install(&store, &host).unwrap();
        fs::remove_file(&installed.executable).unwrap();
        assert_eq!(store.get("wiki"), None);
        assert_eq!(install(&store, &host), Ok(installed));
    }

    #[test]
    fn a_name_that_is_no_id_reaches_no_other_folder() {
        let dir = TempDir::new().unwrap();
        let host = FakeHost::releasing("v1", &manifest("0.1.0", b"one"), b"one");
        install(&Store::new(dir.path()), &host).unwrap();
        fs::create_dir(dir.path().join("inner")).unwrap();
        let inner = Store::new(dir.path().join("inner"));
        assert_eq!(inner.get("../wiki"), None);
        inner.remove("../wiki").unwrap();
        inner.sweep("../wiki");
        assert!(Store::new(dir.path()).get("wiki").is_some());
    }

    #[test]
    fn a_download_past_the_limit_is_refused_however_long_it_goes_on() {
        let dir = TempDir::new().unwrap();
        let endless = std::io::repeat(0);
        assert_eq!(
            download(endless, dir.path(), "", 10).unwrap_err(),
            Error::TooLarge
        );
        assert!(download(&[0; 10][..], dir.path(), &sha256(&[0; 10]), 10).is_ok());
        assert_eq!(files_in(dir.path()), 0);
    }
}
