//! The protocol a driver speaks.
//!
//! A driver is a program of its own that brings the documents of one
//! mounted source — a knowledge base, a wiki — into Arto. Arto starts it and
//! talks to it over its standard input and output: JSON-RPC 2.0 in LSP's
//! framing, the same framing and envelope as Arto's own socket protocol.
//!
//! - [`protocol`](crate#protocol): the methods and what they carry.
//! - [`Client`]: Arto's side, which asks.
//! - [`serve`] and [`Driver`]: the driver's side, which answers.
//!
//! # Protocol
//!
//! Arto sends `initialize` first and nothing else until it is answered.
//! After that it asks [`CHILDREN`], [`READ`] and [`RESOLVE`] as the reader
//! moves through the source, and the driver may send [`CHANGED`] whenever
//! it learns that something it answered is out of date. Arto ends the
//! session with [`EXIT`] or by closing the driver's input.
//!
//! A document or a folder of the source is named by a key the driver chose.
//! Arto never looks inside a key; it only hands it back.

mod client;
mod protocol;
mod server;

pub use client::*;
pub use protocol::*;
pub use server::*;
