//! Models and execution shared by every Built-in lens.
//!
//! The models are run by an engine extension (see `arto-engine`); Arto
//! keeps the models themselves, the answers, and the engine's process.
pub(crate) mod engine;
pub(crate) mod models;

use arto_config::TranslationDirection;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum Error {
    #[error("The model has not been downloaded")]
    NotDownloaded,
    /// No engine extension is installed to run the model.
    #[error("No engine extension is installed")]
    NoEngine,
    /// The engine could not be started, or stopped running.
    #[error("The engine is unavailable: {0}")]
    EngineUnavailable(String),
    /// The engine refused to run on this processor.
    #[error("This computer cannot run the engine: {0}")]
    EngineUnsupported(String),
    /// The engine does not offer what the task needs.
    #[error("The engine does not offer {0}")]
    EngineLacks(Ability),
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
/// What a task needs of the engine, which the engine declares when it
/// starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ability {
    Translate,
    Chat,
}

impl std::fmt::Display for Ability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Translate => "translation",
            Self::Chat => "chat",
        })
    }
}

impl Task {
    pub(crate) fn ability(&self) -> Ability {
        match self {
            Self::Translate(_) => Ability::Translate,
            Self::Chat { .. } => Ability::Chat,
        }
    }

    fn context(&self) -> u32 {
        match self {
            Self::Translate(_) => 4096,
            Self::Chat { context, .. } => context.unwrap_or(4096).clamp(512, 32768),
        }
    }
}

/// How many blocks a page hands over for translation before the first of them
/// is answered.
pub(crate) fn in_flight() -> usize {
    engine::manager().in_flight()
}

pub(crate) async fn complete(
    model: &str,
    task: Task,
    texts: Vec<String>,
    timeout: Duration,
) -> Result<Vec<String>, Error> {
    let path = models::resolve(model)?;
    engine::manager()
        .complete(&path, task, texts, timeout)
        .await
}

/// Stop the engine, as the app quits.
pub(crate) fn stop_all() {
    engine::manager().stop_blocking();
}
