//! Atomic, verified model downloads. Weights belong to the app, not to a lens.

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::time::Duration;

pub(crate) const MODEL_BYTES: u64 = 547_543_232;
pub(crate) const MODEL_SHA256: &str =
    "33deed2822f799de4d15bb03bea1ac40efa7d663d9239ee54cc7f65f5ab92917";
const MODEL_URL: &str = "https://huggingface.co/pfnet/plamo-3-translate-0.8b-GGUF/resolve/7de4409f84a9d70e3a5e87b81e84883d49f77b58/plamo-3-translate-0.8b-Q4_0.gguf";

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Status {
    pub downloading: bool,
    pub downloaded: u64,
    pub error: Option<String>,
}

static STATUS: LazyLock<Mutex<Status>> = LazyLock::new(|| Mutex::new(Status::default()));
static CANCEL: AtomicBool = AtomicBool::new(false);

pub(crate) fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|root| {
        root.join("arto")
            .join("models")
            .join(format!("{MODEL_SHA256}.gguf"))
    })
}

pub(crate) fn installed() -> bool {
    path()
        .and_then(|path| std::fs::metadata(path).ok())
        .is_some_and(|file| file.len() == MODEL_BYTES)
}

pub(crate) fn status() -> Status {
    STATUS.lock().clone()
}

pub(crate) fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Called only by a download action, never by restoring a saved lens.
pub(crate) fn download() {
    {
        let mut status = STATUS.lock();
        if status.downloading {
            return;
        }
        CANCEL.store(false, Ordering::Relaxed);
        *status = Status {
            downloading: true,
            ..Status::default()
        };
    }
    std::thread::spawn(|| {
        let result = (|| {
            let path =
                path().ok_or_else(|| "The model data directory is unavailable".to_string())?;
            let response = ureq::get(MODEL_URL)
                .config()
                .timeout_global(Some(Duration::from_secs(1800)))
                .timeout_recv_body(Some(Duration::from_secs(15)))
                .build()
                .call()
                .map_err(|error| error.to_string())?;
            install(
                response.into_body().into_reader(),
                &path,
                MODEL_BYTES,
                MODEL_SHA256,
                |bytes| {
                    STATUS.lock().downloaded = bytes;
                    !CANCEL.load(Ordering::Relaxed)
                },
            )
        })();
        let mut status = STATUS.lock();
        status.downloading = false;
        status.error = if CANCEL.load(Ordering::Relaxed) {
            None
        } else {
            result.err()
        };
    });
}

pub(crate) fn remove() -> Result<(), String> {
    let mut status = STATUS.lock();
    if status.downloading {
        return Err("The model is being downloaded".to_string());
    }
    if let Some(path) = path() {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    *status = Status::default();
    Ok(())
}

/// Never exposes partial, oversized, cancelled or unverified weights at the final path.
fn install(
    mut reader: impl Read,
    path: &Path,
    size: u64,
    sha256: &str,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(), String> {
    let directory = path
        .parent()
        .ok_or_else(|| "The model path has no parent".to_string())?;
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let temporary = directory.join(format!("{}.part", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let mut digest = Sha256::new();
        let mut count = 0;
        let mut buffer = [0_u8; 128 * 1024];
        loop {
            if !progress(count) {
                return Err("Download cancelled".to_string());
            }
            let read = reader.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            count += read as u64;
            if count > size {
                return Err("The model exceeds its expected size".to_string());
            }
            digest.update(&buffer[..read]);
            file.write_all(&buffer[..read]).map_err(|e| e.to_string())?;
        }
        if count != size || hex(&digest.finalize()) != sha256 {
            return Err("The model download failed verification".to_string());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&temporary, path).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_file(&temporary);
    result
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) const MAX_WEBGPU_MODEL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) const PLAMO_ID: &str = arto_config::TranslationModel::Plamo.id();

/// A managed model id or a reader-selected local GGUF file.
pub(crate) fn resolve(model: &str) -> Result<PathBuf, super::Error> {
    let path = if model == PLAMO_ID {
        if !installed() {
            return Err(super::Error::NotDownloaded);
        }
        path().ok_or(super::Error::NotDownloaded)?
    } else {
        let path = PathBuf::from(model);
        if !path.is_absolute() || path.extension().is_none_or(|extension| extension != "gguf") {
            return Err(super::Error::Runtime(
                "Choose a managed model or an absolute GGUF file path".to_string(),
            ));
        }
        path
    };
    let path = path
        .canonicalize()
        .map_err(|error| super::Error::Runtime(error.to_string()))?;
    let mut magic = [0; 4];
    std::fs::File::open(&path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .map_err(|error| super::Error::Runtime(error.to_string()))?;
    if &magic != b"GGUF" {
        return Err(super::Error::Runtime(
            "The selected file is not a GGUF model".to_string(),
        ));
    }
    Ok(path)
}

pub(crate) fn identity(model: &str) -> String {
    if model == PLAMO_ID {
        return MODEL_SHA256.to_string();
    }
    let path = std::fs::canonicalize(model).unwrap_or_else(|_| PathBuf::from(model));
    match std::fs::metadata(&path) {
        Ok(metadata) => format!(
            "{}:{}:{:?}",
            path.display(),
            metadata.len(),
            metadata.modified()
        ),
        Err(_) => path.display().to_string(),
    }
}

// Only a model selected by a lens is exposed to the WebView. A URL cannot
// select an arbitrary filesystem path.
static EXPOSED: LazyLock<Mutex<std::collections::HashMap<String, PathBuf>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
#[cfg(any(not(all(target_os = "macos", target_arch = "aarch64")), test))]
pub(crate) fn expose(path: PathBuf) -> String {
    let key = super::model_key(&path);
    EXPOSED.lock().insert(key.clone(), path);
    key
}
pub(crate) fn exposed(key: &str) -> Option<PathBuf> {
    EXPOSED.lock().get(key).cloned()
}

#[cfg(test)]
mod model_selection_tests {
    use super::*;
    #[test]
    fn local_models_require_a_gguf_file_and_have_a_file_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("chat.gguf");
        std::fs::write(&path, b"GGUFtest").unwrap();
        let selected = path.to_str().unwrap();
        assert_eq!(resolve(selected).unwrap(), path.canonicalize().unwrap());
        let before = identity(selected);
        std::fs::write(&path, b"GGUFchanged").unwrap();
        assert_ne!(before, identity(selected));
        std::fs::write(&path, b"not a model").unwrap();
        assert!(resolve(selected).is_err());
        assert!(resolve("relative.gguf").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_weights_become_installed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("model.gguf");
        let hash = hex(&Sha256::digest(b"GGUF"));
        install(&b"GGUF"[..], &path, 4, &hash, |_| true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"GGUF");
        assert!(install(&b"BAD!"[..], &path, 4, &hash, |_| true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"GGUF");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn cancellation_and_truncation_leave_no_weights_or_partial_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("model.gguf");
        assert!(install(&b"GGUF"[..], &path, 4, "", |_| false).is_err());
        assert!(install(&b"G"[..], &path, 4, "", |_| true).is_err());
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
