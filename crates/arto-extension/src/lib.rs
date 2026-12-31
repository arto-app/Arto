//! Extensions a reader adds to Arto.
//!
//! An extension is a driver (see `arto-driver`) or an engine (see
//! `arto-engine`) that its author releases on GitHub, described by a
//! manifest beside it. [`Releases`] finds the latest
//! one a [`Repository`] offers, and a [`Store`] keeps those the reader
//! accepted. Nothing here runs on its own: every request to the network is
//! one the caller asked for.

mod error;
#[cfg(test)]
mod fake;
mod manifest;
mod release;
mod store;
mod transport;

pub use error::*;
pub use manifest::*;
pub use release::*;
pub use store::*;
pub use transport::*;
