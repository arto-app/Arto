//! A driver that brings a Slite workspace into Arto, read only.
//!
//! The workspace's channels are the top of the tree; under each are its
//! notes, and under a note the notes nested in it. A note is read as
//! Markdown, headed by what Slite knows about it — its review state, when it
//! was last edited, the columns of a collection's row — and its links to
//! other notes lead to those notes inside Arto.
//!
//! It signs in with an API key from Slite's Settings > API, printed by the
//! mount's `apiKeyCommand` or read from `SLITE_API_KEY`.

mod api;
mod driver;
mod markdown;
mod model;

pub use api::{Api, ApiError, HttpApi};
pub use driver::SliteDriver;
