//! Models and execution shared by every Built-in lens.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod metal;
pub(crate) mod models;
#[cfg(any(not(all(target_os = "macos", target_arch = "aarch64")), test))]
mod webgpu;

use arto_config::TranslationDirection;
use std::{path::Path, time::Duration};

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("The model has not been downloaded")]
    NotDownloaded,
    #[error("The built-in inference engine is unavailable")]
    HostUnavailable,
    #[error("Built-in inference failed: {0}")]
    Runtime(String),
    #[error("The model returned an incomplete answer")]
    InvalidOutput,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Task {
    Translate(TranslationDirection),
    Chat {
        system: Option<String>,
        context: Option<u32>,
    },
}
impl Task {
    fn context(&self) -> u32 {
        match self {
            Self::Translate(_) => 4096,
            Self::Chat { context, .. } => context.unwrap_or(4096).clamp(512, 32768),
        }
    }
}

/// How many blocks a page hands over for translation before the first of them
/// is answered.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) const TRANSLATIONS_IN_FLIGHT: usize = metal::TRANSLATIONS_IN_FLIGHT;
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub(crate) const TRANSLATIONS_IN_FLIGHT: usize = 1;

pub(crate) fn use_host() {
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    webgpu::use_host();
}

pub(crate) fn model_key(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(models::identity(&path.to_string_lossy()).as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) async fn complete(
    model: &str,
    task: Task,
    texts: Vec<String>,
    timeout: Duration,
) -> Result<Vec<String>, Error> {
    let path = models::resolve(model)?;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        metal::complete(path, task, texts, timeout).await
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        webgpu::complete(path, task, texts, timeout).await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn webgpu_remains_buildable_on_metal_hosts() {
        // Referencing both entry points keeps the other platform's adapter in
        // the host's type checking, without opening a window or initializing it.
        std::hint::black_box(super::webgpu::complete);
        std::hint::black_box(super::webgpu::use_host);
    }
}
