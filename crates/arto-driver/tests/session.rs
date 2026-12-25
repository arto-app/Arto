//! A session between a client and a driver, end to end, over in-memory
//! pipes standing in for the driver's standard streams.

use arto_driver::*;
use serde_json::{json, Value};
use std::io::{BufReader, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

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

/// A source of two documents, one with a page under it.
#[derive(Default)]
struct Wiki {
    notifier: Option<Notifier>,
}

fn entry(key: &str, title: &str, kind: EntryKind) -> Entry {
    Entry {
        key: key.into(),
        title: title.into(),
        kind,
        url: None,
    }
}

impl Driver for Wiki {
    fn initialize(
        &mut self,
        settings: Value,
        notifier: Notifier,
    ) -> Result<InitializeResult, DriverError> {
        if settings["token"].is_null() {
            return Err(DriverError::sign_in_required("run `wiki login` first"));
        }
        self.notifier = Some(notifier);
        Ok(InitializeResult {
            root: entry("", "Wiki", EntryKind::Container),
            capabilities: Capabilities {
                fetch: true,
                search: true,
            },
        })
    }

    fn children(&mut self, key: &str) -> Result<Vec<Entry>, DriverError> {
        match key {
            "" => Ok(vec![
                entry("guide", "Guide", EntryKind::Both),
                entry("faq", "FAQ", EntryKind::Document),
            ]),
            "guide" => Ok(vec![entry("setup", "Setup", EntryKind::Document)]),
            _ => Err(DriverError::not_found(format!("no {key}"))),
        }
    }

    fn read(&mut self, key: &str) -> Result<ReadResult, DriverError> {
        if key == "faq" {
            // Announce a change mid-session, the way a driver that polls
            // its source would.
            if let Some(notifier) = &self.notifier {
                notifier.changed(vec!["guide".into()]).unwrap();
            }
        }
        Ok(ReadResult {
            title: key.to_uppercase(),
            text: format!("# {key}\n"),
            url: Some(format!("https://wiki.example/{key}")),
        })
    }

    fn resolve(&mut self, _from: &str, target: &str) -> Result<Option<String>, DriverError> {
        Ok(target.strip_suffix(".md").map(str::to_string))
    }

    fn fetch(&mut self, from: &str, target: &str) -> Result<Fetched, DriverError> {
        match (from, target) {
            ("guide", "logo.png") => Ok(Fetched {
                media_type: "image/png".into(),
                bytes: vec![0x89, b'P', b'N', b'G', 0, 255],
            }),
            _ => Err(DriverError::not_found(format!("no {target}"))),
        }
    }

    fn search(&mut self, query: &str, limit: u32) -> Result<Vec<Entry>, DriverError> {
        let all = [
            entry("guide", "Guide", EntryKind::Both),
            entry("faq", "FAQ", EntryKind::Document),
            entry("setup", "Setup", EntryKind::Document),
        ];
        Ok(all
            .into_iter()
            .filter(|entry| entry.title.to_lowercase().contains(&query.to_lowercase()))
            .take(limit as usize)
            .collect())
    }
}

struct Session {
    client: Client,
    changes: mpsc::Receiver<ChangedParams>,
}

fn start(driver: Wiki) -> Session {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(driver, driver_input, driver_output));
    let (changed, changes) = mpsc::channel();
    let client = Client::connect(arto_input, arto_output, move |params| {
        let _ = changed.send(params);
    });
    Session { client, changes }
}

fn signed_in() -> Value {
    json!({"token": "t"})
}

#[test]
fn a_driver_answers_for_its_source() {
    let session = start(Wiki::default());
    let client = &session.client;

    let root = client.initialize(signed_in()).unwrap().root;
    assert_eq!(root.title, "Wiki");
    assert_eq!(
        client
            .children("")
            .unwrap()
            .into_iter()
            .map(|entry| entry.key)
            .collect::<Vec<_>>(),
        ["guide", "faq"]
    );
    assert_eq!(client.children("guide").unwrap()[0].title, "Setup");
    assert_eq!(client.read("setup").unwrap().text, "# setup\n");
    assert_eq!(
        client.resolve("guide", "setup.md").unwrap(),
        Some("setup".to_string())
    );
    assert_eq!(client.resolve("guide", "https://elsewhere").unwrap(), None);
}

#[test]
fn a_key_that_names_nothing_is_reported_as_not_found() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    let error = session.client.children("gone").unwrap_err();

    assert!(error.is_not_found(), "{error:?}");
}

#[test]
fn a_driver_that_needs_signing_in_says_so_and_how() {
    let session = start(Wiki::default());

    let error = session.client.initialize(json!({})).unwrap_err();

    assert!(error.is_sign_in_required());
    assert_eq!(error.to_string(), "run `wiki login` first (code -32010)");
}

#[test]
fn nothing_is_answered_before_initialize() {
    let session = start(Wiki::default());

    let error = session.client.children("").unwrap_err();

    match error {
        ClientError::Refused(refusal) => assert_eq!(refusal.code, -32002),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_change_the_driver_notices_reaches_arto() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    session.client.read("faq").unwrap();

    let change = session
        .changes
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(change.keys, ["guide"]);
}

#[test]
fn requests_from_several_threads_get_their_own_answers() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    let readers: Vec<_> = ["faq", "guide", "setup"]
        .into_iter()
        .map(|key| {
            let client = session.client.clone();
            std::thread::spawn(move || (key, client.read(key).unwrap().title))
        })
        .collect();

    for reader in readers {
        let (key, title) = reader.join().unwrap();
        assert_eq!(title, key.to_uppercase());
    }
}

#[test]
fn a_request_waiting_on_a_driver_that_goes_away_is_told_so() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    // A driver that reads the request, then exits without answering.
    std::thread::spawn(move || {
        let mut driver_input = driver_input;
        let _ = arto_lsp::read_message(&mut driver_input);
        drop(driver_output);
    });
    let client = Client::connect(arto_input, arto_output, |_| {});

    let error = client.read("anything").unwrap_err();

    assert_eq!(error, ClientError::Disconnected);
}

#[test]
fn exit_ends_the_session() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    let served = std::thread::spawn(move || serve(Wiki::default(), driver_input, driver_output));
    let client = Client::connect(arto_input, arto_output, |_| {});
    client.initialize(signed_in()).unwrap();

    client.exit();

    served.join().unwrap().unwrap();
}

#[test]
fn a_change_may_be_answered_by_asking_the_driver_again() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(Wiki::default(), driver_input, driver_output));
    let client = std::sync::Arc::new(std::sync::OnceLock::<Client>::new());
    let (reread, rereads) = mpsc::channel();
    let asking = client.clone();
    let connected = Client::connect(arto_input, arto_output, move |change| {
        let client = asking.get().unwrap();
        for key in change.keys {
            let _ = reread.send(client.read(&key).map(|document| document.title));
        }
    });
    let _ = client.set(connected.clone());
    connected.initialize(signed_in()).unwrap();

    connected.read("faq").unwrap();

    let title = rereads.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(title, Ok("GUIDE".to_string()));
}

#[test]
fn once_the_driver_is_gone_a_new_request_fails_at_once() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    // Keep the driver's input open, so only its output says it is gone.
    std::thread::spawn(move || {
        drop(driver_output);
        std::thread::sleep(Duration::from_secs(60));
        drop(driver_input);
    });
    let client = Client::connect(arto_input, arto_output, |_| {});
    let _ = client.read("first");

    let started = std::time::Instant::now();
    let error = client.read("second").unwrap_err();

    assert_eq!(error, ClientError::Disconnected);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn exit_closes_the_driver_s_input_even_for_a_driver_that_ignores_it() {
    let (mut driver_input, arto_output) = pipe();
    let (arto_input, _driver_output) = pipe();
    let (ended, end) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(Some(_)) = arto_lsp::read_message(&mut driver_input) {}
        let _ = ended.send(());
    });
    let client = Client::connect(arto_input, arto_output, |_| {});

    client.exit();

    end.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(client.read("after").unwrap_err(), ClientError::Disconnected);
}

#[test]
fn a_protocol_version_the_driver_does_not_speak_is_refused() {
    let (driver_input, mut arto_output) = pipe();
    let (mut arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(Wiki::default(), driver_input, driver_output));
    let request = arto_lsp::Request::new(
        1,
        INITIALIZE,
        Some(json!({"protocolVersion": PROTOCOL_VERSION + 1, "settings": signed_in()})),
    );
    let body = arto_lsp::Message::from(request).to_bytes().unwrap();
    arto_lsp::write_message(&mut arto_output, &body).unwrap();

    let answer = arto_lsp::read_message(&mut arto_input).unwrap().unwrap();

    let arto_lsp::Message::Response(response) = arto_lsp::Message::from_bytes(&answer).unwrap()
    else {
        panic!("expected a response");
    };
    assert_eq!(response.into_result().unwrap_err().code, -32600);
}

#[test]
fn initialize_is_refused_once_the_session_is_initialized() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    let error = session.client.initialize(signed_in()).unwrap_err();

    match error {
        ClientError::Refused(refusal) => assert_eq!(refusal.code, -32600),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A source with one document too large to send.
struct Huge;

impl Driver for Huge {
    fn initialize(&mut self, _: Value, _: Notifier) -> Result<InitializeResult, DriverError> {
        Ok(InitializeResult {
            root: entry("", "Huge", EntryKind::Container),
            capabilities: Capabilities::default(),
        })
    }

    fn children(&mut self, _: &str) -> Result<Vec<Entry>, DriverError> {
        Ok(vec![])
    }

    fn read(&mut self, key: &str) -> Result<ReadResult, DriverError> {
        let text = if key == "huge" {
            "x".repeat(arto_lsp::MAX_BODY_BYTES)
        } else {
            String::new()
        };
        Ok(ReadResult {
            title: key.into(),
            text,
            url: None,
        })
    }

    fn resolve(&mut self, _: &str, _: &str) -> Result<Option<String>, DriverError> {
        Ok(None)
    }
}

#[test]
fn an_answer_too_large_to_send_fails_alone() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(Huge, driver_input, driver_output));
    let client = Client::connect(arto_input, arto_output, |_| {});
    client.initialize(Value::Null).unwrap();

    let error = client.read("huge").unwrap_err();

    assert!(matches!(error, ClientError::Refused(_)), "{error:?}");
    assert_eq!(client.read("small").unwrap().title, "small");
}

/// A source that announces more changed keys than one message holds.
struct Restless;

impl Driver for Restless {
    fn initialize(
        &mut self,
        _: Value,
        notifier: Notifier,
    ) -> Result<InitializeResult, DriverError> {
        let key = "k".repeat(1024);
        let keys = vec![key; arto_lsp::MAX_BODY_BYTES / 1024 + 1];
        notifier.changed(keys).unwrap();
        Ok(InitializeResult {
            root: entry("", "Restless", EntryKind::Container),
            capabilities: Capabilities::default(),
        })
    }

    fn children(&mut self, _: &str) -> Result<Vec<Entry>, DriverError> {
        Ok(vec![])
    }

    fn read(&mut self, _: &str) -> Result<ReadResult, DriverError> {
        Err(DriverError::not_found("nothing"))
    }

    fn resolve(&mut self, _: &str, _: &str) -> Result<Option<String>, DriverError> {
        Ok(None)
    }
}

#[test]
fn too_many_changed_keys_are_sent_as_a_change_to_anything() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(Restless, driver_input, driver_output));
    let (changed, changes) = mpsc::channel();
    let client = Client::connect(arto_input, arto_output, move |params| {
        let _ = changed.send(params);
    });

    client.initialize(Value::Null).unwrap();

    let change = changes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(change.keys.is_empty());
    assert!(client.children("").unwrap().is_empty());
}

#[test]
fn a_request_too_large_to_send_fails_alone() {
    let session = start(Wiki::default());
    let settings = json!({"token": "t", "padding": "x".repeat(arto_lsp::MAX_BODY_BYTES)});

    let error = session.client.initialize(settings).unwrap_err();

    assert_eq!(error, ClientError::TooLarge);
    assert_eq!(
        session.client.initialize(signed_in()).unwrap().root.title,
        "Wiki"
    );
}

/// A source whose top is too large to send.
struct HugeRoot {
    calls: usize,
}

impl Driver for HugeRoot {
    fn initialize(&mut self, _: Value, _: Notifier) -> Result<InitializeResult, DriverError> {
        self.calls += 1;
        let title = if self.calls == 1 {
            "x".repeat(arto_lsp::MAX_BODY_BYTES)
        } else {
            "Root".to_string()
        };
        Ok(InitializeResult {
            root: entry("", &title, EntryKind::Container),
            capabilities: Capabilities::default(),
        })
    }

    fn children(&mut self, _: &str) -> Result<Vec<Entry>, DriverError> {
        Ok(vec![])
    }

    fn read(&mut self, _: &str) -> Result<ReadResult, DriverError> {
        Err(DriverError::not_found("nothing"))
    }

    fn resolve(&mut self, _: &str, _: &str) -> Result<Option<String>, DriverError> {
        Ok(None)
    }
}

#[test]
fn an_initialize_whose_answer_could_not_be_sent_can_be_tried_again() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(HugeRoot { calls: 0 }, driver_input, driver_output));
    let client = Client::connect(arto_input, arto_output, |_| {});

    assert!(client.initialize(Value::Null).is_err());

    assert_eq!(client.initialize(Value::Null).unwrap().root.title, "Root");
}

#[test]
fn a_driver_says_what_more_it_can_do() {
    let session = start(Wiki::default());

    let capabilities = session.client.initialize(signed_in()).unwrap().capabilities;

    assert_eq!(
        capabilities,
        Capabilities {
            fetch: true,
            search: true
        }
    );
}

#[test]
fn a_file_a_document_names_arrives_byte_for_byte() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    let fetched = session.client.fetch("guide", "logo.png").unwrap();

    assert_eq!(fetched.media_type, "image/png");
    assert_eq!(fetched.bytes, [0x89, b'P', b'N', b'G', 0, 255]);
    assert!(session
        .client
        .fetch("guide", "missing.png")
        .unwrap_err()
        .is_not_found());
}

#[test]
fn a_search_finds_documents_across_the_source() {
    let session = start(Wiki::default());
    session.client.initialize(signed_in()).unwrap();

    let found = session.client.search("u", 10).unwrap();

    assert_eq!(
        found
            .iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>(),
        ["guide", "setup"]
    );
    assert_eq!(session.client.search("u", 1).unwrap().len(), 1);
}

/// A driver that offers nothing beyond what every driver answers.
struct Plain;

impl Driver for Plain {
    fn initialize(&mut self, _: Value, _: Notifier) -> Result<InitializeResult, DriverError> {
        Ok(InitializeResult {
            root: entry("", "Plain", EntryKind::Container),
            capabilities: Capabilities::default(),
        })
    }

    fn children(&mut self, _: &str) -> Result<Vec<Entry>, DriverError> {
        Ok(vec![])
    }

    fn read(&mut self, _: &str) -> Result<ReadResult, DriverError> {
        Err(DriverError::not_found("nothing"))
    }

    fn resolve(&mut self, _: &str, _: &str) -> Result<Option<String>, DriverError> {
        Ok(None)
    }
}

#[test]
fn a_driver_that_offers_nothing_more_still_answers_without_breaking() {
    let (driver_input, arto_output) = pipe();
    let (arto_input, driver_output) = pipe();
    std::thread::spawn(move || serve(Plain, driver_input, driver_output));
    let client = Client::connect(arto_input, arto_output, |_| {});

    let capabilities = client.initialize(Value::Null).unwrap().capabilities;

    assert_eq!(capabilities, Capabilities::default());
    assert!(client.fetch("", "a.png").unwrap_err().is_not_found());
    assert!(client.search("a", 5).unwrap().is_empty());
}

#[test]
fn an_initialize_answer_without_capabilities_offers_none() {
    let result: InitializeResult =
        serde_json::from_value(json!({"root": {"key": "", "title": "Old", "kind": "container"}}))
            .unwrap();

    assert_eq!(result.capabilities, Capabilities::default());
}
