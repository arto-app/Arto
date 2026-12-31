//! The protocol an engine speaks.
//!
//! An engine is a program of its own that runs the models of Arto's
//! Built-in lenses: the translator, a local chat model. Arto starts it when
//! a Built-in lens first asks and talks to it over its standard input and
//! output: JSON-RPC 2.0 in LSP's framing, the same framing and envelope as
//! Arto's drivers and its own socket protocol.
//!
//! - [`protocol`](crate#protocol): the methods and what they carry.
//! - [`Client`]: Arto's side, which asks.
//!
//! # Protocol
//!
//! Arto sends `initialize` first and nothing else until it is answered.
//! After that it asks [`TRANSLATE`] and [`CHAT`] for as many texts at a
//! time as it likes, gives up on one with [`CANCEL`], and ends the session
//! with [`EXIT`] or by closing the engine's input. The engine may send
//! [`PROGRESS`] while a model loads.
//!
//! The engine is handed the path of a model file Arto has downloaded and
//! checked. It reaches the network for nothing and writes no file.

mod client;
mod protocol;

pub use client::*;
pub use protocol::*;
