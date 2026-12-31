//! A release host in memory, for the tests.

use crate::{current_target, Error, Releases, Transport};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;

const HOST: &str = "https://releases.example";
pub(crate) const REPOSITORY: &str = "acme/arto-driver-wiki";

#[derive(Default, Clone)]
pub(crate) struct FakeHost {
    located: HashMap<String, String>,
    files: HashMap<String, Vec<u8>>,
}

impl FakeHost {
    pub(crate) fn releasing(tag: &str, manifest: &Value, program: &[u8]) -> Self {
        let mut host = Self::default();
        host.release(tag, manifest, program);
        host
    }

    pub(crate) fn release(&mut self, tag: &str, manifest: &Value, program: &[u8]) {
        self.redirect(
            "releases/latest",
            REPOSITORY,
            &format!("releases/tag/{tag}"),
        );
        self.serve(tag, "arto-extension.json", manifest.to_string().as_bytes());
        self.serve(tag, "driver", program);
    }

    pub(crate) fn redirect(&mut self, from: &str, repository: &str, to: &str) {
        self.located.insert(
            format!("{HOST}/{REPOSITORY}/{from}"),
            format!("{HOST}/{repository}/{to}"),
        );
    }

    pub(crate) fn locate_as(&mut self, asked: &str, repository: &str, to: &str) {
        self.located.insert(
            format!("{HOST}/{asked}/releases/latest"),
            format!("{HOST}/{repository}/{to}"),
        );
    }

    pub(crate) fn serve(&mut self, tag: &str, asset: &str, bytes: &[u8]) {
        self.files.insert(
            format!("{HOST}/{REPOSITORY}/releases/download/{tag}/{asset}"),
            bytes.to_vec(),
        );
    }

    pub(crate) fn releases(&self) -> Releases<Self> {
        Releases::on(HOST, self.clone())
    }
}

impl Transport for FakeHost {
    fn locate(&self, url: &str) -> Result<Option<String>, Error> {
        Ok(self.located.get(url).cloned())
    }

    fn open(&self, url: &str) -> Result<Option<Box<dyn Read>>, Error> {
        Ok(self.files.get(url).cloned().map(|bytes| {
            let reader: Box<dyn Read> = Box::new(std::io::Cursor::new(bytes));
            reader
        }))
    }
}

/// The manifest of a wiki driver whose program here is `program`.
pub(crate) fn manifest(version: &str, program: &[u8]) -> Value {
    json!({
        "manifestVersion": 1,
        "id": "wiki",
        "name": "Wiki",
        "version": version,
        "description": "Read a wiki",
        "protocolVersion": 1,
        "executables": {
            current_target(): {"asset": "driver", "sha256": sha256(program)}
        }
    })
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
