//! A driver served on a thread over in-memory pipes, standing in for one
//! started as a program, for the tests of the registry and of the source.

use super::*;
use crate::config::Mount;
use arto_driver::{
    serve, Capabilities, Client, Driver, DriverError, Entry, EntryKind, Fetched, InitializeResult,
    Notifier, ReadResult,
};
use arto_types::RemoteLocation;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tempfile::TempDir;

pub(crate) struct PipeReader {
    chunks: mpsc::Receiver<Vec<u8>>,
    buffer: Vec<u8>,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.buffer.is_empty() {
            match self.chunks.recv() {
                Ok(chunk) => self.buffer = chunk,
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buffer.len());
        out[..n].copy_from_slice(&self.buffer[..n]);
        self.buffer.drain(..n);
        Ok(n)
    }
}

pub(crate) struct PipeWriter(mpsc::Sender<Vec<u8>>);

impl Write for PipeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(bytes.to_vec())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn pipe() -> (BufReader<PipeReader>, PipeWriter) {
    let (sender, chunks) = mpsc::channel();
    (
        BufReader::new(PipeReader {
            chunks,
            buffer: Vec::new(),
        }),
        PipeWriter(sender),
    )
}

pub(crate) fn entry(key: &str, title: &str, kind: EntryKind) -> Entry {
    Entry {
        key: key.into(),
        title: title.into(),
        kind,
        url: Some(format!("https://wiki.example/{key}")),
    }
}

/// What the tests can see of the drivers a [`FakeConnector`] started.
#[derive(Default)]
pub(crate) struct Probe {
    pub(crate) connects: AtomicUsize,
    pub(crate) children_asked: AtomicUsize,
    pub(crate) reads: AtomicUsize,
    /// Whether the driver's process exits once told the session is over.
    pub(crate) exits_when_told: AtomicBool,
    pub(crate) process_log: parking_lot::Mutex<Vec<&'static str>>,
    /// Holds a read of `slow` until something is sent on it.
    pub(crate) slow: parking_lot::Mutex<Option<mpsc::Receiver<()>>>,
    /// How many times `initialize` was begun, and what holds it until
    /// something is sent on it.
    pub(crate) inits: AtomicUsize,
    pub(crate) init_gate: parking_lot::Mutex<Option<mpsc::Receiver<()>>>,
    /// Whether the reader has signed in; a driver started without it
    /// refuses to initialize.
    pub(crate) signed_in: AtomicBool,
    pub(crate) notifier: parking_lot::Mutex<Option<Notifier>>,
    /// What the driver says it can do beyond the methods every driver
    /// answers.
    pub(crate) capabilities: parking_lot::Mutex<Capabilities>,
    /// The top of the source, when it is not the default folder keyed "".
    pub(crate) root: parking_lot::Mutex<Option<Entry>>,
    pub(crate) fetches: AtomicUsize,
    pub(crate) searches: AtomicUsize,
    /// What a key lists instead of what it lists by default: documents
    /// moved in the source.
    pub(crate) moved: parking_lot::Mutex<HashMap<String, Vec<Entry>>>,
}

/// A wiki of a page with a page under it, and a document beside them.
pub(crate) struct Wiki {
    pub(crate) probe: Arc<Probe>,
}

impl Driver for Wiki {
    fn initialize(
        &mut self,
        _: Value,
        notifier: Notifier,
    ) -> Result<InitializeResult, DriverError> {
        self.probe.inits.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = self.probe.init_gate.lock().take() {
            let _ = gate.recv();
        }
        if !self.probe.signed_in.load(Ordering::SeqCst) {
            return Err(DriverError::sign_in_required("run `wiki login` first"));
        }
        *self.probe.notifier.lock() = Some(notifier);
        Ok(InitializeResult {
            root: self
                .probe
                .root
                .lock()
                .clone()
                .unwrap_or_else(|| entry("", "Wiki", EntryKind::Container)),
            capabilities: *self.probe.capabilities.lock(),
        })
    }

    fn children(&mut self, key: &str) -> Result<Vec<Entry>, DriverError> {
        self.probe.children_asked.fetch_add(1, Ordering::SeqCst);
        if let Some(moved) = self.probe.moved.lock().get(key) {
            return Ok(moved.clone());
        }
        match key {
            "" | "top" => Ok(vec![
                entry("guide", "Guide", EntryKind::Both),
                entry("faq", "FAQ", EntryKind::Document),
            ]),
            "guide" => Ok(vec![entry("setup", "Setup", EntryKind::Document)]),
            _ => Err(DriverError::not_found(format!("{key} is gone"))),
        }
    }

    fn read(&mut self, key: &str) -> Result<ReadResult, DriverError> {
        // A driver that falls over mid-session: its streams close with it.
        assert_ne!(key, "crash", "the driver crashed");
        self.probe.reads.fetch_add(1, Ordering::SeqCst);
        if key == "slow" {
            if let Some(gate) = self.probe.slow.lock().take() {
                let _ = gate.recv();
            }
        }
        Ok(ReadResult {
            title: key.to_uppercase(),
            text: format!("# {key}\n"),
            url: None,
        })
    }

    fn resolve(&mut self, from: &str, target: &str) -> Result<Option<String>, DriverError> {
        if target == "locked.md" {
            return Err(DriverError::sign_in_required("run `wiki login` first"));
        }
        // A link whose answer depends on the document it is written in.
        if target == "sibling.md" {
            return Ok(Some(format!("{from}-sibling")));
        }
        Ok(target.strip_suffix(".md").map(str::to_string))
    }

    fn fetch(&mut self, from: &str, target: &str) -> Result<Fetched, DriverError> {
        self.probe.fetches.fetch_add(1, Ordering::SeqCst);
        match (from, target) {
            ("faq", "images/chart.png") => Ok(Fetched {
                media_type: "image/png".into(),
                bytes: vec![1, 2, 3],
            }),
            ("setup", "images/chart.png") => Ok(Fetched {
                media_type: "image/png".into(),
                bytes: vec![4, 5, 6],
            }),
            _ => Err(DriverError::not_found(format!("{target} is gone"))),
        }
    }

    fn search(&mut self, query: &str, _limit: u32) -> Result<Vec<Entry>, DriverError> {
        self.probe.searches.fetch_add(1, Ordering::SeqCst);
        Ok([
            entry("faq", "FAQ", EntryKind::Document),
            entry("setup", "Setup", EntryKind::Document),
        ]
        .into_iter()
        .filter(|entry| entry.title.to_lowercase().contains(&query.to_lowercase()))
        .collect())
    }
}

pub(crate) struct FakeConnector {
    pub(crate) probe: Arc<Probe>,
}

impl Connector for FakeConnector {
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, Failure> {
        self.probe.connects.fetch_add(1, Ordering::SeqCst);
        let (driver_input, arto_output) = pipe();
        let (arto_input, driver_output) = pipe();
        let driver = Wiki {
            probe: self.probe.clone(),
        };
        std::thread::spawn(move || serve(driver, driver_input, driver_output));
        Ok(Connection {
            client: Client::connect(arto_input, arto_output, on_changed),
            settings: mount.settings.clone(),
            process: Some(Box::new(FakeProcess {
                probe: self.probe.clone(),
            })),
        })
    }
}

/// A driver's process as the tests see it: whether it exits when told to
/// is the probe's to say, and what was done to it is written down there.
pub(crate) struct FakeProcess {
    pub(crate) probe: Arc<Probe>,
}

impl DriverProcess for FakeProcess {
    fn has_exited(&mut self) -> bool {
        let exits = self.probe.exits_when_told.load(Ordering::SeqCst);
        if exits {
            self.probe.process_log.lock().push("exited");
        }
        exits
    }

    fn kill(&mut self) {
        self.probe.process_log.lock().push("kill");
    }

    fn wait(&mut self) {
        self.probe.process_log.lock().push("wait");
    }
}

pub(crate) struct Unstartable;

impl Connector for Unstartable {
    fn connect(&self, _: &Mount, _: OnChanged) -> Result<Connection, Failure> {
        Err(Failure::NotStarted(
            "wiki-driver: No such file or directory".into(),
        ))
    }
}

pub(crate) fn mount(id: &str) -> Mount {
    Mount {
        driver: None,
        id: id.into(),
        label: id.to_uppercase(),
        command: vec!["wiki-driver".into()],
        settings: Value::Null,
    }
}

pub(crate) fn titles_in(dir: &TempDir) -> Shared<Titles> {
    Shared::load(JsonFile::at(dir.path().join("titles.json")))
}

pub(crate) struct Fixture {
    pub(crate) registry: Registry,
    pub(crate) probe: Arc<Probe>,
    pub(crate) _dir: TempDir,
}

pub(crate) fn signed_in_wiki() -> Fixture {
    let probe = Arc::new(Probe::default());
    probe.signed_in.store(true, Ordering::SeqCst);
    let dir = TempDir::new().unwrap();
    let registry = Registry::new(
        FakeConnector {
            probe: probe.clone(),
        },
        titles_in(&dir),
    )
    .with_grace(Duration::from_millis(20));
    registry.configure(&[mount("wiki")]);
    Fixture {
        registry,
        probe,
        _dir: dir,
    }
}

pub(crate) fn at(key: &str) -> RemoteLocation {
    RemoteLocation::new("wiki", key)
}

pub(crate) fn keys(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.key.as_str()).collect()
}

/// What was done to the driver's process, once something has.
pub(crate) fn process_log(probe: &Probe) -> Vec<&'static str> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let log = probe.process_log.lock().clone();
        if log.len() >= 2 || log == ["exited"] || std::time::Instant::now() > deadline {
            return log;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn wait_for(
    changes: &mut tokio::sync::broadcast::Receiver<SourceChange>,
) -> SourceChange {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match changes.try_recv() {
            Ok(change) => return change,
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                if std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("no change announced: {error:?}"),
        }
    }
}
