/// Why an extension could not be found or installed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{0:?} does not name a GitHub repository as owner/repository")]
    InvalidRepository(String),
    #[error("{0} has no release with an Arto extension")]
    NotFound(String),
    #[error("{from} has moved to {to}")]
    Moved { from: String, to: String },
    #[error("the release could not be reached: {0}")]
    Unreachable(String),
    #[error("the extension's manifest is not valid: {0}")]
    InvalidManifest(String),
    #[error("the extension needs another version of Arto")]
    Unsupported,
    #[error("the extension has no program for this system")]
    NotForThisSystem,
    #[error("the extension is larger than Arto accepts")]
    TooLarge,
    #[error("the downloaded program does not match its checksum")]
    Corrupt,
    #[error("{id:?} is already installed from {repository}")]
    InstalledFromElsewhere { id: String, repository: String },
    #[error("the extension could not be saved: {0}")]
    Storage(String),
}
