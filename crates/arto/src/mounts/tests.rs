//! The registry against a driver served on a thread over in-memory pipes.

use super::*;
use crate::config::Mount;
use arto_driver::{serve, Client, Driver, DriverError, EntryKind, InitializeResult, Notifier};
use serde_json::Value;
use std::io::{BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tempfile::TempDir;

struct PipeReader {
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

struct PipeWriter(mpsc::Sender<Vec<u8>>);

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

fn pipe() -> (BufReader<PipeReader>, PipeWriter) {
    let (sender, chunks) = mpsc::channel();
    (
        BufReader::new(PipeReader {
            chunks,
            buffer: Vec::new(),
        }),
        PipeWriter(sender),
    )
}

fn entry(key: &str, title: &str, kind: EntryKind) -> Entry {
    Entry {
        key: key.into(),
        title: title.into(),
        kind,
        url: Some(format!("https://wiki.example/{key}")),
    }
}

/// What the tests can see of the drivers a [`FakeConnector`] started.
#[derive(Default)]
struct Probe {
    connects: AtomicUsize,
    children_asked: AtomicUsize,
    reads: AtomicUsize,
    /// Whether the driver's process exits once told the session is over.
    exits_when_told: AtomicBool,
    process_log: parking_lot::Mutex<Vec<&'static str>>,
    /// Holds a read of `slow` until something is sent on it.
    slow: parking_lot::Mutex<Option<mpsc::Receiver<()>>>,
    /// How many times `initialize` was begun, and what holds it until
    /// something is sent on it.
    inits: AtomicUsize,
    init_gate: parking_lot::Mutex<Option<mpsc::Receiver<()>>>,
    /// Whether the reader has signed in; a driver started without it
    /// refuses to initialize.
    signed_in: AtomicBool,
    notifier: parking_lot::Mutex<Option<Notifier>>,
}

/// A wiki of a page with a page under it, and a document beside them.
struct Wiki {
    probe: Arc<Probe>,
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
            root: entry("", "Wiki", EntryKind::Container),
        })
    }

    fn children(&mut self, key: &str) -> Result<Vec<Entry>, DriverError> {
        self.probe.children_asked.fetch_add(1, Ordering::SeqCst);
        match key {
            "" => Ok(vec![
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

    fn resolve(&mut self, _from: &str, target: &str) -> Result<Option<String>, DriverError> {
        Ok(target.strip_suffix(".md").map(str::to_string))
    }
}

struct FakeConnector {
    probe: Arc<Probe>,
}

impl Connector for FakeConnector {
    fn connect(&self, _: &Mount, on_changed: OnChanged) -> Result<Connection, String> {
        self.probe.connects.fetch_add(1, Ordering::SeqCst);
        let (driver_input, arto_output) = pipe();
        let (arto_input, driver_output) = pipe();
        let driver = Wiki {
            probe: self.probe.clone(),
        };
        std::thread::spawn(move || serve(driver, driver_input, driver_output));
        Ok(Connection {
            client: Client::connect(arto_input, arto_output, on_changed),
            process: Some(Box::new(FakeProcess {
                probe: self.probe.clone(),
            })),
        })
    }
}

/// A driver's process as the tests see it: whether it exits when told to
/// is the probe's to say, and what was done to it is written down there.
struct FakeProcess {
    probe: Arc<Probe>,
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

struct Unstartable;

impl Connector for Unstartable {
    fn connect(&self, _: &Mount, _: OnChanged) -> Result<Connection, String> {
        Err("wiki-driver: No such file or directory".into())
    }
}

fn mount(id: &str) -> Mount {
    Mount {
        id: id.into(),
        label: id.to_uppercase(),
        command: vec!["wiki-driver".into()],
        settings: Value::Null,
    }
}

fn titles_in(dir: &TempDir) -> Shared<Titles> {
    Shared::load(JsonFile::at(dir.path().join("titles.json")))
}

struct Fixture {
    registry: Registry,
    probe: Arc<Probe>,
    _dir: TempDir,
}

fn signed_in_wiki() -> Fixture {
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

fn at(key: &str) -> RemoteLocation {
    RemoteLocation::new("wiki", key)
}

fn keys(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.key.as_str()).collect()
}

#[test]
fn a_driver_is_started_once_on_first_use() {
    let wiki = signed_in_wiki();
    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Idle));

    let root = wiki.registry.root("wiki").unwrap();
    wiki.registry.children(&at("")).unwrap();

    assert_eq!(root.title, "Wiki");
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
}

#[test]
fn requests_made_at_once_start_one_driver() {
    let wiki = Arc::new(signed_in_wiki());

    let askers: Vec<_> = (0..4)
        .map(|_| {
            let wiki = wiki.clone();
            std::thread::spawn(move || wiki.registry.root("wiki").map(|root| root.title))
        })
        .collect();

    for asker in askers {
        assert_eq!(asker.join().unwrap(), Ok("Wiki".to_string()));
    }
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
}

#[test]
fn a_driver_s_own_message_is_shown_to_the_reader_as_it_is() {
    for failure in [
        Failure::SignInRequired("run `wiki login` first".into()),
        Failure::NotFound("run `wiki login` first".into()),
        Failure::Refused("run `wiki login` first".into()),
    ] {
        assert_eq!(reader_message(&failure), "run `wiki login` first");
    }
}

#[test]
fn a_listing_is_asked_for_once_and_kept() {
    let wiki = signed_in_wiki();

    let first = wiki.registry.children(&at("")).unwrap();
    let again = wiki.registry.children(&at("")).unwrap();

    assert_eq!(keys(&first), ["guide", "faq"]);
    assert_eq!(first, again);
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_change_to_a_key_forgets_its_listing_and_is_announced() {
    let wiki = signed_in_wiki();
    let mut changes = wiki.registry.subscribe();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(vec!["guide".into()]).unwrap();
    let change = wait_for(&mut changes);

    assert_eq!(
        change,
        SourceChange {
            mount: "wiki".into(),
            keys: vec!["guide".into()]
        }
    );
    assert!(change.touches(&at("guide")));
    assert!(!change.touches(&at("")));
    assert_eq!(wiki.registry.cached_children(&at("guide")), None);
    assert!(wiki.registry.cached_children(&at("")).is_some());
}

#[test]
fn a_change_without_keys_forgets_everything_of_the_mount() {
    let wiki = signed_in_wiki();
    let mut changes = wiki.registry.subscribe();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.read(&at("faq")).unwrap();

    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(Vec::new()).unwrap();
    let change = wait_for(&mut changes);

    assert!(change.touches(&at("faq")));
    assert_eq!(wiki.registry.cached_children(&at("")), None);
    wiki.registry.children(&at("")).unwrap();
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 2);
}

#[test]
fn a_document_forgotten_is_read_from_its_driver_again() {
    let wiki = signed_in_wiki();
    wiki.registry.read(&at("faq")).unwrap();
    let reads = wiki.probe.reads.load(Ordering::SeqCst);

    wiki.registry.read(&at("faq")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), reads);

    wiki.registry.forget_document(&at("faq"));
    wiki.registry.read(&at("faq")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), reads + 1);
}

#[test]
fn an_answer_overtaken_by_a_change_is_handed_back_but_not_kept() {
    let wiki = Arc::new(signed_in_wiki());
    wiki.registry.root("wiki").unwrap();
    let (release, gate) = mpsc::channel();
    *wiki.probe.slow.lock() = Some(gate);
    let mut changes = wiki.registry.subscribe();

    let reading = {
        let wiki = wiki.clone();
        std::thread::spawn(move || wiki.registry.read(&at("slow")))
    };
    while wiki.probe.reads.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let notifier = wiki.probe.notifier.lock().clone().unwrap();
    notifier.changed(vec!["slow".into()]).unwrap();
    wait_for(&mut changes);
    release.send(()).unwrap();

    assert_eq!(reading.join().unwrap().unwrap().text, "# slow\n");
    wiki.registry.read(&at("slow")).unwrap();
    assert_eq!(wiki.probe.reads.load(Ordering::SeqCst), 2);
}

#[test]
fn a_mount_s_listings_forgotten_are_asked_for_again() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    wiki.registry.forget_listings("wiki");

    assert_eq!(wiki.registry.cached_children(&at("")), None);
    assert_eq!(wiki.registry.cached_children(&at("guide")), None);
    wiki.registry.children(&at("")).unwrap();
    assert_eq!(wiki.probe.children_asked.load(Ordering::SeqCst), 3);
}

#[test]
fn titles_and_urls_are_learned_from_listings_and_reads() {
    let wiki = signed_in_wiki();

    wiki.registry.children(&at("")).unwrap();
    wiki.registry.read(&at("setup")).unwrap();

    let named = |key| wiki.registry.title(&Location::Remote(at(key)));
    assert_eq!(named("guide"), Some("Guide".into()));
    assert_eq!(named("setup"), Some("SETUP".into()));
    assert_eq!(named("unseen"), None);
    assert_eq!(
        wiki.registry.url(&Location::Remote(at("faq"))),
        Some("https://wiki.example/faq".into())
    );
    assert_eq!(wiki.registry.kind(&at("guide")), Some(EntryKind::Both));
}

#[test]
fn a_title_learned_once_is_known_to_the_next_session() {
    let dir = TempDir::new().unwrap();
    let probe = Arc::new(Probe::default());
    probe.signed_in.store(true, Ordering::SeqCst);
    {
        let registry = Registry::new(
            FakeConnector {
                probe: probe.clone(),
            },
            titles_in(&dir),
        );
        registry.configure(&[mount("wiki")]);
        registry.children(&at("")).unwrap();
        registry.stop_all();
    }

    let later = Registry::new(FakeConnector { probe }, titles_in(&dir));

    assert_eq!(
        later.title(&Location::Remote(at("faq"))),
        Some("FAQ".into())
    );
}

#[test]
fn a_file_has_no_title_from_a_driver() {
    let wiki = signed_in_wiki();

    assert_eq!(
        wiki.registry
            .title(&Location::from(std::path::Path::new("/a.md"))),
        None
    );
}

#[test]
fn a_driver_that_needs_signing_in_fails_and_is_tried_again_when_asked_again() {
    let wiki = signed_in_wiki();
    wiki.probe.signed_in.store(false, Ordering::SeqCst);

    let failure = wiki.registry.root("wiki").unwrap_err();

    assert!(failure.is_sign_in_required());
    assert_eq!(failure.to_string(), "run `wiki login` first");
    assert_eq!(
        wiki.registry.status("wiki"),
        Some(MountStatus::Failed(failure))
    );

    wiki.probe.signed_in.store(true, Ordering::SeqCst);
    assert_eq!(wiki.registry.root("wiki").unwrap().title, "Wiki");
    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 2);
}

#[test]
fn a_driver_that_cannot_be_started_says_why() {
    let dir = TempDir::new().unwrap();
    let registry = Registry::new(Unstartable, titles_in(&dir));
    registry.configure(&[mount("wiki")]);

    let failure = registry.children(&at("")).unwrap_err();

    assert_eq!(
        failure,
        Failure::NotStarted("wiki-driver: No such file or directory".into())
    );
}

#[test]
fn a_key_that_names_nothing_is_not_found() {
    let wiki = signed_in_wiki();

    let failure = wiki.registry.children(&at("gone")).unwrap_err();

    assert_eq!(failure, Failure::NotFound("gone is gone".into()));
}

#[test]
fn a_mount_that_is_not_configured_is_unknown() {
    let wiki = signed_in_wiki();

    assert_eq!(wiki.registry.root("elsewhere"), Err(Failure::Unknown));
    assert_eq!(wiki.registry.status("elsewhere"), None);
}

#[test]
fn a_resolved_link_is_a_document_of_the_same_mount() {
    let wiki = signed_in_wiki();

    let resolved = wiki.registry.resolve(&at("guide"), "setup.md").unwrap();
    let nowhere = wiki
        .registry
        .resolve(&at("guide"), "https://elsewhere")
        .unwrap();

    assert_eq!(resolved, Some(Location::Remote(at("setup"))));
    assert_eq!(nowhere, None);
}

#[test]
fn an_entry_s_parent_is_the_listing_it_was_seen_in() {
    let wiki = signed_in_wiki();

    wiki.registry.children(&at("")).unwrap();
    wiki.registry.children(&at("guide")).unwrap();

    assert_eq!(wiki.registry.parent(&at("setup")), Some(at("guide")));
    assert_eq!(wiki.registry.parent(&at("guide")), Some(at("")));
    assert_eq!(wiki.registry.parent(&at("")), None);
    assert_eq!(wiki.registry.ancestors(&at("setup")), [at("guide"), at("")]);
}

#[test]
fn a_mount_taken_out_of_the_configuration_is_stopped_and_forgotten() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();
    let mut changes = wiki.registry.subscribe();

    wiki.registry.configure(&[]);

    assert_eq!(wiki.registry.status("wiki"), None);
    assert_eq!(wiki.registry.cached_children(&at("")), None);
    assert!(wait_for(&mut changes).touches(&at("")));
}

#[test]
fn a_mount_left_as_it_was_keeps_its_driver() {
    let wiki = signed_in_wiki();
    wiki.registry.children(&at("")).unwrap();

    wiki.registry.configure(&[mount("wiki"), mount("kb")]);
    wiki.registry.children(&at("")).unwrap();

    assert_eq!(wiki.probe.connects.load(Ordering::SeqCst), 1);
    assert_eq!(wiki.registry.status("kb"), Some(MountStatus::Idle));
}

#[test]
fn the_mount_s_row_is_a_folder_until_its_driver_says_what_the_top_is() {
    assert_eq!(root_row_kind(None), EntryKind::Container);
    for kind in [EntryKind::Document, EntryKind::Both, EntryKind::Container] {
        assert_eq!(root_row_kind(Some(&entry("top", "Home", kind))), kind);
    }
}

/// What was done to the driver's process, once something has.
fn process_log(probe: &Probe) -> Vec<&'static str> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let log = probe.process_log.lock().clone();
        if log.len() >= 2 || log == ["exited"] || std::time::Instant::now() > deadline {
            return log;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_driver_that_exits_when_told_is_left_to_exit() {
    let wiki = signed_in_wiki();
    wiki.probe.exits_when_told.store(true, Ordering::SeqCst);
    wiki.registry.root("wiki").unwrap();

    wiki.registry.configure(&[]);

    assert_eq!(process_log(&wiki.probe), ["exited"]);
}

#[test]
fn a_driver_that_ignores_being_told_to_exit_is_killed_after_a_grace() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();

    wiki.registry.stop_all();

    assert_eq!(process_log(&wiki.probe), ["kill", "wait"]);
}

#[test]
fn a_driver_that_goes_away_is_shut_down_and_marked_failed() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    // The notifier holds the driver's output open; a crashed driver holds
    // nothing.
    wiki.probe.notifier.lock().take();

    let failure = wiki.registry.read(&at("crash")).unwrap_err();

    assert!(matches!(failure, Failure::Unreachable(_)), "{failure:?}");
    assert_eq!(
        wiki.registry.status("wiki"),
        Some(MountStatus::Failed(failure))
    );
    assert_eq!(process_log(&wiki.probe), ["kill", "wait"]);
}

#[test]
fn a_driver_that_finishes_starting_after_its_mount_was_taken_out_is_stopped() {
    let wiki = Arc::new(signed_in_wiki());
    let (release, gate) = mpsc::channel();
    *wiki.probe.init_gate.lock() = Some(gate);
    let starting = {
        let wiki = wiki.clone();
        std::thread::spawn(move || wiki.registry.root("wiki"))
    };
    while wiki.probe.inits.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }

    wiki.registry.configure(&[]);
    release.send(()).unwrap();

    assert_eq!(starting.join().unwrap(), Err(Failure::Unknown));
    assert_eq!(wiki.registry.status("wiki"), None);
    assert_eq!(process_log(&wiki.probe), ["kill", "wait"]);
}

#[test]
fn a_failure_of_a_session_since_replaced_leaves_the_new_one_alone() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    let first = wiki.registry.session_id("wiki").unwrap();
    wiki.registry.stop_all();
    let root = wiki.registry.root("wiki").unwrap();

    wiki.registry.fail_session(
        "wiki",
        first,
        Failure::Unreachable("the driver is no longer running".into()),
    );

    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
    assert_eq!(wiki.registry.session_id("wiki"), Some(first + 1));
}

#[test]
fn a_mount_is_drawn_afresh_when_its_definition_changes() {
    let moved = Mount {
        settings: serde_json::json!({"workspace": "other"}),
        ..mount("wiki")
    };

    assert_eq!(drawing_key(&mount("wiki")), drawing_key(&mount("wiki")));
    assert_ne!(drawing_key(&mount("wiki")), drawing_key(&moved));
    assert_ne!(drawing_key(&mount("wiki")), drawing_key(&mount("kb")));
}

#[test]
fn a_failure_of_a_session_from_before_a_reconfiguration_leaves_the_new_one_alone() {
    let wiki = signed_in_wiki();
    wiki.registry.root("wiki").unwrap();
    let old = wiki.registry.session_id("wiki").unwrap();
    wiki.registry.configure(&[Mount {
        settings: serde_json::json!({"workspace": "other"}),
        ..mount("wiki")
    }]);
    let root = wiki.registry.root("wiki").unwrap();

    wiki.registry.fail_session(
        "wiki",
        old,
        Failure::Unreachable("the driver is no longer running".into()),
    );

    assert_eq!(wiki.registry.status("wiki"), Some(MountStatus::Ready(root)));
}

#[test]
fn a_mount_is_interned_once() {
    assert!(std::ptr::eq(intern("wiki"), intern(&String::from("wiki"))));
}

fn wait_for(changes: &mut tokio::sync::broadcast::Receiver<SourceChange>) -> SourceChange {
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
