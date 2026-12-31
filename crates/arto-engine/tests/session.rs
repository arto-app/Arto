//! A session between the client and an engine, end to end, over in-memory
//! pipes standing in for the engine's standard streams.

use arto_engine::*;
use arto_lsp::{read_message, write_message, Message, Notification, Response, ResponseError};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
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

/// What the fake engine was told, for the tests to look at.
#[derive(Default)]
struct Heard {
    initialize: Vec<Value>,
    /// How many translate and chat requests came.
    asked: usize,
    cancelled: Vec<Value>,
    exited: bool,
    input_closed: bool,
}

/// An engine that upper-cases what it translates and echoes what it chats,
/// fails a text saying "fail", never answers one saying "slow" until it is
/// cancelled, and dies on one saying "die". On a processor `below_floor`
/// it refuses to start at all.
fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    heard: Arc<Mutex<Heard>>,
    below_floor: bool,
) {
    let mut slow = Vec::new();
    while let Ok(Some(body)) = read_message(&mut input) {
        let message = Message::from_bytes(&body).unwrap();
        let mut write = |message: Message| {
            write_message(&mut output, &message.to_bytes().unwrap()).unwrap();
        };
        match message {
            Message::Request(request) => {
                let params = request.params.unwrap_or_default();
                let result = match request.method.as_str() {
                    INITIALIZE if below_floor => Err(ResponseError {
                        code: CPU_UNSUPPORTED,
                        message: "this processor lacks dotprod".into(),
                        data: None,
                    }),
                    INITIALIZE => {
                        heard.lock().unwrap().initialize.push(params.clone());
                        Ok(json!({
                            "engine": {"name": "fake", "version": "0.0.1", "backend": "cpu"},
                            "capabilities": {"translate": true, "chat": true, "concurrency": 4, "progress": true, "modelFile": "required"},
                            "devices": [{"name": "CPU", "description": "the cpu", "backend": "CPU", "memoryTotal": 1}]
                        }))
                    }
                    TRANSLATE | CHAT => {
                        heard.lock().unwrap().asked += 1;
                        let texts: Vec<String> =
                            serde_json::from_value(params["texts"].clone()).unwrap();
                        if texts.iter().any(|text| text == "slow") {
                            slow.push(request.id);
                            continue;
                        }
                        if texts.iter().any(|text| text == "die") {
                            return;
                        }
                        write(
                            Notification::new(
                                PROGRESS,
                                Some(json!({"model": params["model"], "loaded": 0.5})),
                            )
                            .into(),
                        );
                        let answers: Vec<Value> = texts
                            .iter()
                            .map(|text| {
                                if text == "fail" {
                                    json!({"error": {"code": INVALID_OUTPUT, "message": "no answer"}})
                                } else if request.method == TRANSLATE {
                                    json!({"text": text.to_uppercase()})
                                } else {
                                    json!({"text": format!("{}: {text}", params["system"])})
                                }
                            })
                            .collect();
                        Ok(json!({"texts": answers}))
                    }
                    _ => Err(ResponseError::new(
                        arto_lsp::ErrorCode::MethodNotFound,
                        "no such method",
                    )),
                };
                let response = match result {
                    Ok(result) => Response::result(request.id, result),
                    Err(error) => Response::error(request.id, error),
                };
                write(response.into());
            }
            Message::Notification(notification) if notification.method == CANCEL => {
                let params = notification.params.unwrap_or_default();
                heard.lock().unwrap().cancelled.push(params.clone());
                let id: arto_lsp::RequestId = serde_json::from_value(params["id"].clone()).unwrap();
                if let Some(at) = slow.iter().position(|slow| *slow == id) {
                    slow.remove(at);
                    write(
                        Response::error(
                            id,
                            ResponseError {
                                code: REQUEST_CANCELLED,
                                message: "cancelled".into(),
                                data: None,
                            },
                        )
                        .into(),
                    );
                }
            }
            Message::Notification(notification) if notification.method == EXIT => {
                heard.lock().unwrap().exited = true;
            }
            other => panic!("the engine was sent {other:?}"),
        }
    }
    heard.lock().unwrap().input_closed = true;
}

struct Session {
    client: Client,
    heard: Arc<Mutex<Heard>>,
    progress: mpsc::Receiver<ProgressParams>,
}

fn start() -> Session {
    start_on(false)
}

fn start_on(below_floor: bool) -> Session {
    let (engine_input, arto_output) = pipe();
    let (arto_input, engine_output) = pipe();
    let heard = Arc::new(Mutex::new(Heard::default()));
    let serving = heard.clone();
    std::thread::spawn(move || serve(engine_input, engine_output, serving, below_floor));
    let (reported, progress) = mpsc::channel();
    let client = Client::connect(arto_input, arto_output, move |params| {
        let _ = reported.send(params);
    });
    Session {
        client,
        heard,
        progress,
    }
}

const PATIENCE: Duration = Duration::from_secs(5);

fn translate(texts: &[&str]) -> TranslateParams {
    TranslateParams {
        model: Some("/models/plamo.gguf".into()),
        direction: Direction::Switch(Switch::JapaneseEnglish),
        texts: texts.iter().map(|text| text.to_string()).collect(),
    }
}

fn text(text: &str) -> Answer {
    Answer::Text { text: text.into() }
}

#[tokio::test]
async fn initialize_names_the_device_and_learns_what_the_engine_offers() {
    let session = start();

    let answer = session
        .client
        .initialize(Device::Cpu, PATIENCE)
        .await
        .unwrap();

    assert_eq!(answer.engine.backend, "cpu");
    assert!(answer.capabilities.translate);
    assert_eq!(answer.capabilities.concurrency, 4);
    assert_eq!(answer.devices[0].name, "CPU");
    assert_eq!(
        session.heard.lock().unwrap().initialize,
        [json!({"protocolVersion": PROTOCOL_VERSION, "device": "cpu"})]
    );
}

#[tokio::test]
async fn each_text_is_answered_in_order_or_says_why_it_is_not() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    let answers = session
        .client
        .translate(translate(&["one", "fail", "two"]), PATIENCE)
        .await
        .unwrap();

    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0], text("ONE"));
    assert!(
        matches!(&answers[1], Answer::Failed { error } if error.code == INVALID_OUTPUT),
        "{:?}",
        answers[1]
    );
    assert_eq!(answers[2], text("TWO"));

    let chat = session
        .client
        .chat(
            ChatParams {
                model: Some("/models/chat.gguf".into()),
                system: Some("Be brief.".into()),
                context_length: None,
                texts: vec!["hello".into()],
            },
            PATIENCE,
        )
        .await
        .unwrap();
    assert_eq!(chat, [text("\"Be brief.\": hello")]);
}

#[tokio::test]
async fn progress_is_reported_while_a_model_loads() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    session
        .client
        .translate(translate(&["one"]), PATIENCE)
        .await
        .unwrap();

    let progress = session.progress.recv_timeout(PATIENCE).unwrap();
    assert_eq!(progress.model, "/models/plamo.gguf");
    assert_eq!(progress.loaded, 0.5);
}

#[tokio::test]
async fn a_request_given_up_on_is_cancelled_at_the_engine() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    let slow = session.client.translate(translate(&["slow"]), PATIENCE);
    let given_up = tokio::time::timeout(Duration::from_millis(50), slow).await;
    assert!(given_up.is_err());

    let answers = session
        .client
        .translate(translate(&["after"]), PATIENCE)
        .await
        .unwrap();
    assert_eq!(answers, [text("AFTER")]);
    let cancelled = &session.heard.lock().unwrap().cancelled;
    assert_eq!(cancelled.len(), 1, "{cancelled:?}");
    assert_eq!(cancelled[0]["id"], json!(2));
}

#[tokio::test]
async fn a_request_that_takes_too_long_times_out_and_is_cancelled() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    let error = session
        .client
        .translate(translate(&["slow"]), Duration::from_millis(50))
        .await
        .unwrap_err();

    assert_eq!(error, ClientError::TimedOut);
    let answers = session
        .client
        .translate(translate(&["after"]), PATIENCE)
        .await
        .unwrap();
    assert_eq!(answers, [text("AFTER")]);
    assert_eq!(session.heard.lock().unwrap().cancelled.len(), 1);
}

/// What holds an engine's input shut: writes into it block until it is
/// opened, as writes into a full pipe do, and it remembers that one
/// reached it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
    reached: AtomicBool,
}

fn open(gate: &Gate) {
    *gate.open.lock().unwrap() = true;
    gate.changed.notify_all();
}

/// Wait until the writer thread is blocked at the gate.
async fn reached(gate: &Gate) {
    let deadline = std::time::Instant::now() + PATIENCE;
    while !gate.reached.load(Ordering::Acquire) {
        assert!(
            std::time::Instant::now() < deadline,
            "nothing was written to the engine"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// The input of an engine that reads nothing until its gate opens.
struct GatedInput {
    inner: PipeWriter,
    gate: Arc<Gate>,
}

impl Write for GatedInput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut open = self.gate.open.lock().unwrap();
        self.gate.reached.store(true, Ordering::Release);
        while !*open {
            open = self.gate.changed.wait(open).unwrap();
        }
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A session with an engine that takes nothing until `gate` is opened.
fn start_behind() -> (Session, Arc<Gate>) {
    let (engine_input, arto_output) = pipe();
    let (arto_input, engine_output) = pipe();
    let gate = Arc::new(Gate::default());
    let arto_output = GatedInput {
        inner: arto_output,
        gate: gate.clone(),
    };
    let heard = Arc::new(Mutex::new(Heard::default()));
    let serving = heard.clone();
    std::thread::spawn(move || serve(engine_input, engine_output, serving, false));
    let (reported, progress) = mpsc::channel();
    let client = Client::connect(arto_input, arto_output, move |params| {
        let _ = reported.send(params);
    });
    (
        Session {
            client,
            heard,
            progress,
        },
        gate,
    )
}

/// Ask, from as many tasks, more than the client holds for an engine that
/// is behind. The tasks are the caller's to keep: each ends when its
/// request fails.
async fn overload(client: &Client) -> Vec<tokio::task::JoinHandle<()>> {
    let tasks: Vec<_> = (0..100)
        .map(|_| {
            let client = client.clone();
            tokio::spawn(async move {
                let _ = client.translate(translate(&["hello"]), PATIENCE).await;
            })
        })
        .collect();
    // The first task to end was refused: the client holds all it will.
    let deadline = std::time::Instant::now() + PATIENCE;
    while !tasks.iter().any(|task| task.is_finished()) {
        assert!(
            std::time::Instant::now() < deadline,
            "no request was refused"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tasks
}

#[tokio::test]
async fn an_engine_that_stops_reading_is_not_sent_more_than_the_client_holds() {
    let (session, _gate) = start_behind();

    let _tasks = overload(&session.client).await;

    assert_eq!(
        session
            .client
            .translate(translate(&["more"]), PATIENCE)
            .await
            .unwrap_err(),
        ClientError::Overloaded
    );
    assert!(session.client.is_open());
}

#[tokio::test]
async fn a_request_given_up_on_before_it_is_written_is_never_written() {
    let (session, gate) = start_behind();
    let soon = Duration::from_millis(50);

    // The first is being written, and blocks there; the second waits.
    let (first, second) = tokio::join!(
        session.client.translate(translate(&["first"]), soon),
        async {
            reached(&gate).await;
            session.client.translate(translate(&["second"]), soon).await
        },
    );
    assert_eq!(first.unwrap_err(), ClientError::TimedOut);
    assert_eq!(second.unwrap_err(), ClientError::TimedOut);

    open(&gate);
    let answers = session
        .client
        .translate(translate(&["third"]), PATIENCE)
        .await
        .unwrap();

    assert_eq!(answers, vec![text("THIRD")]);
    let heard = session.heard.lock().unwrap();
    assert_eq!(heard.asked, 2, "the first and the third");
    assert_eq!(heard.cancelled.len(), 1, "the first alone");
}

#[tokio::test]
async fn exit_closes_the_input_even_of_an_engine_that_is_behind() {
    let (session, gate) = start_behind();
    let _tasks = overload(&session.client).await;

    session.client.exit();
    open(&gate);

    let deadline = std::time::Instant::now() + PATIENCE;
    while !session.heard.lock().unwrap().input_closed {
        assert!(
            std::time::Instant::now() < deadline,
            "the engine's input was never closed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(session.heard.lock().unwrap().exited);
}

#[tokio::test]
async fn an_engine_that_is_gone_fails_every_request_as_disconnected() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    let error = session
        .client
        .translate(translate(&["die"]), PATIENCE)
        .await
        .unwrap_err();

    assert_eq!(error, ClientError::Disconnected);
    assert!(!session.client.is_open());
    assert_eq!(
        session
            .client
            .translate(translate(&["after"]), PATIENCE)
            .await
            .unwrap_err(),
        ClientError::Disconnected
    );
}

#[tokio::test]
async fn an_engine_that_refuses_to_start_says_why_in_its_own_code() {
    let session = start_on(true);

    let error = session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap_err();

    assert_eq!(error.code(), Some(CPU_UNSUPPORTED));
    assert!(error.to_string().contains("dotprod"), "{error}");
    assert!(session.client.is_open());
}

#[tokio::test]
async fn exit_ends_the_session_at_the_engine() {
    let session = start();
    session
        .client
        .initialize(Device::Auto, PATIENCE)
        .await
        .unwrap();

    session.client.exit();

    let deadline = std::time::Instant::now() + PATIENCE;
    while !session.heard.lock().unwrap().exited {
        assert!(
            std::time::Instant::now() < deadline,
            "the engine never heard exit"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!session.client.is_open());
    assert_eq!(
        session
            .client
            .translate(translate(&["after"]), PATIENCE)
            .await
            .unwrap_err(),
        ClientError::Disconnected
    );
}
