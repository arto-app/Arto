use crate::protocol::*;
use arto_lsp::{
    read_message, write_message, Message, Notification, Request, ResponseError, MAX_BODY_BYTES,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClientError {
    /// The engine answered with an error.
    #[error("{0}")]
    Refused(ResponseError),
    /// The engine is gone, or its output stopped making sense.
    #[error("the engine is no longer running")]
    Disconnected,
    #[error("the engine did not answer in time")]
    TimedOut,
    /// The engine has not taken the requests sent before this one, which
    /// was not sent.
    #[error("the engine is not keeping up with requests")]
    Overloaded,
    /// The request is larger than an engine reads; it was not sent.
    #[error("the request is too large to send to the engine")]
    TooLarge,
    /// What the engine answered is not what the method returns.
    #[error("the engine answered something unexpected: {0}")]
    Malformed(String),
}

impl ClientError {
    /// The code the engine refused with, if it did.
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Refused(error) => Some(error.code),
            _ => None,
        }
    }
}

type Outcome = Result<Value, ResponseError>;

/// The requests waiting for an answer, and whether one can still come.
///
/// One lock for both, so a request cannot be registered after the session
/// ended and then wait out its whole timeout for an answer nothing will
/// deliver.
#[derive(Default)]
struct Waiting {
    open: bool,
    requests: HashMap<i64, oneshot::Sender<Outcome>>,
}

/// A message on its way to the writer thread.
enum Outgoing {
    /// A request, which can be taken back as long as it is here.
    Request {
        id: i64,
        body: Vec<u8>,
    },
    Notice(Vec<u8>),
    /// The last message: the engine's input is closed once it is written.
    Last(Vec<u8>),
}

/// How many requests may wait for the writer thread before another is
/// refused as overloaded, so that an engine that stops reading its input
/// does not hold every request made until then. Notifications are not
/// counted: a cancel is small, and there is at most one per request sent.
const OUTBOX_LIMIT: usize = 64;

/// What the writer thread is to write. Writing happens there, never on a
/// caller's thread: an engine that stops reading fills the pipe, and a
/// write into a full pipe blocks with no timeout of its own.
#[derive(Default)]
struct Outbox {
    state: Mutex<OutboxState>,
    wake: Condvar,
}

#[derive(Default)]
struct OutboxState {
    queue: VecDeque<Outgoing>,
    /// How many of the queue are requests.
    requests: usize,
    /// Nothing more will be written: the writer thread is gone, or the
    /// client is.
    ended: bool,
}

impl Outbox {
    fn state(&self) -> MutexGuard<'_, OutboxState> {
        // Nothing held under this lock can be left half-done by a panic: it
        // is only ever a push, a pop, a removal or a flag.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, item: Outgoing) -> Result<(), ClientError> {
        let mut state = self.state();
        if state.ended {
            return Err(ClientError::Disconnected);
        }
        if let Outgoing::Request { .. } = item {
            if state.requests >= OUTBOX_LIMIT {
                return Err(ClientError::Overloaded);
            }
            state.requests += 1;
        }
        state.queue.push_back(item);
        self.wake.notify_one();
        Ok(())
    }

    /// Take request `id` back if it has not been written yet; whether it
    /// was.
    fn withdraw(&self, id: i64) -> bool {
        let mut state = self.state();
        let Some(at) = state
            .queue
            .iter()
            .position(|item| matches!(item, Outgoing::Request { id: queued, .. } if *queued == id))
        else {
            return false;
        };
        state.queue.remove(at);
        state.requests -= 1;
        true
    }

    /// The next message to write, once there is one; `None` once nothing
    /// more will come.
    fn next(&self) -> Option<Outgoing> {
        let mut state = self.state();
        loop {
            if let Some(item) = state.queue.pop_front() {
                if let Outgoing::Request { .. } = item {
                    state.requests -= 1;
                }
                return Some(item);
            }
            if state.ended {
                return None;
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Nothing more will be queued: the client is gone. What is queued is
    /// still written.
    fn end(&self) {
        self.state().ended = true;
        self.wake.notify_all();
    }

    /// Nothing more will be written: the writer is gone. What is queued
    /// would only be held, so it is dropped.
    fn abandon(&self) {
        let mut state = self.state();
        state.queue.clear();
        state.requests = 0;
        state.ended = true;
    }
}

struct Inner {
    outbox: Arc<Outbox>,
    waiting: Mutex<Waiting>,
    next_id: AtomicI64,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.outbox.end();
    }
}

impl Inner {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        // Nothing held under this lock can be left half-done by a panic: it
        // is only ever an insert, a remove or a clear.
        self.waiting
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The session is over: tell every request still waiting, and refuse
    /// the ones that come after.
    fn close(&self) {
        let mut waiting = self.waiting();
        waiting.open = false;
        waiting.requests.clear();
    }

    /// Hand `message` to the writer thread, as request `id` if it is one.
    fn send(&self, message: &Message, id: Option<i64>) -> Result<(), ClientError> {
        let body = message
            .to_bytes()
            .map_err(|error| ClientError::Malformed(error.to_string()))?;
        // An engine ends the session over a message past the framing's
        // limit, so the one request is refused here instead.
        if body.len() > MAX_BODY_BYTES {
            return Err(ClientError::TooLarge);
        }
        self.outbox.push(match id {
            Some(id) => Outgoing::Request { id, body },
            None => Outgoing::Notice(body),
        })
    }
}

/// Arto's side of a session with one engine.
///
/// Every request waits until the engine answers, its timeout passes, or
/// the engine goes away. A request whose future is dropped before it is
/// answered is cancelled at the engine. Requests from several tasks may be
/// outstanding at once.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    /// Talk to an engine whose output is `reader` and whose input is
    /// `writer`. `on_progress` is called, on the thread that reads the
    /// engine, for every [`PROGRESS`] it sends.
    pub fn connect(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
        on_progress: impl Fn(ProgressParams) + Send + 'static,
    ) -> Self {
        let outbox = Arc::new(Outbox::default());
        let inner = Arc::new(Inner {
            outbox: outbox.clone(),
            waiting: Mutex::new(Waiting {
                open: true,
                ..Waiting::default()
            }),
            next_id: AtomicI64::new(1),
        });
        let writing = Arc::downgrade(&inner);
        spawn("arto-engine-writer", move || {
            write_all(writer, outbox, writing)
        });
        let listening = Arc::downgrade(&inner);
        spawn("arto-engine-reader", move || {
            listen(reader, listening, on_progress)
        });
        Self { inner }
    }

    /// Whether the engine can still be asked.
    pub fn is_open(&self) -> bool {
        self.inner.waiting().open
    }

    pub async fn initialize(
        &self,
        device: Device,
        timeout: Duration,
    ) -> Result<InitializeResult, ClientError> {
        self.call(
            INITIALIZE,
            InitializeParams {
                protocol_version: PROTOCOL_VERSION,
                device,
            },
            timeout,
        )
        .await
    }

    /// Ask only an engine whose [`Capabilities::translate`] is set.
    pub async fn translate(
        &self,
        params: TranslateParams,
        timeout: Duration,
    ) -> Result<Vec<Answer>, ClientError> {
        let result: TextsResult = self.call(TRANSLATE, params, timeout).await?;
        Ok(result.texts)
    }

    /// Ask only an engine whose [`Capabilities::chat`] is set.
    pub async fn chat(
        &self,
        params: ChatParams,
        timeout: Duration,
    ) -> Result<Vec<Answer>, ClientError> {
        let result: TextsResult = self.call(CHAT, params, timeout).await?;
        Ok(result.texts)
    }

    /// End the session: say `exit`, then close the engine's input. The
    /// engine is expected to exit; one that does not is the caller's to
    /// stop. Requests still waiting, and any made after, fail as
    /// disconnected.
    pub fn exit(&self) {
        let exit = Message::from(Notification::new(EXIT, None))
            .to_bytes()
            .expect("an exit notification serializes");
        let _ = self.inner.outbox.push(Outgoing::Last(exit));
        self.inner.close();
    }

    async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
        timeout: Duration,
    ) -> Result<R, ClientError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let params = serde_json::to_value(params)
            .map_err(|error| ClientError::Malformed(error.to_string()))?;
        let (answered, answer) = oneshot::channel();
        {
            let mut waiting = self.inner.waiting();
            if !waiting.open {
                return Err(ClientError::Disconnected);
            }
            waiting.requests.insert(id, answered);
        }
        let mut pending = Pending {
            inner: self.inner.clone(),
            id,
            settled: false,
        };
        if let Err(error) = self
            .inner
            .send(&Request::new(id, method, Some(params)).into(), Some(id))
        {
            pending.settled = true;
            self.inner.waiting().requests.remove(&id);
            return Err(error);
        }
        let outcome = match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(outcome)) => outcome,
            // The sender went with the session, so there is nothing to
            // cancel.
            Ok(Err(_)) => {
                pending.settled = true;
                return Err(ClientError::Disconnected);
            }
            Err(_) => return Err(ClientError::TimedOut),
        };
        pending.settled = true;
        let value = outcome.map_err(ClientError::Refused)?;
        serde_json::from_value(value).map_err(|error| ClientError::Malformed(error.to_string()))
    }
}

/// A request in flight. Dropped before its answer came, it is taken back
/// if it was not written yet, and otherwise cancelled at the engine, which
/// answers it with [`REQUEST_CANCELLED`] to nobody.
struct Pending {
    inner: Arc<Inner>,
    id: i64,
    settled: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if self.inner.waiting().requests.remove(&self.id).is_none() {
            return;
        }
        if self.inner.outbox.withdraw(self.id) {
            return;
        }
        let params = serde_json::to_value(CancelParams { id: self.id.into() })
            .expect("a request id serializes");
        let _ = self
            .inner
            .send(&Notification::new(CANCEL, Some(params)).into(), None);
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .expect("spawning a thread only fails when the system is out of resources");
}

/// Write each message to the engine's input, until the last one is
/// written, the client is dropped or the input breaks.
fn write_all(mut writer: impl Write, outbox: Arc<Outbox>, inner: Weak<Inner>) {
    while let Some(next) = outbox.next() {
        let (body, last) = match next {
            Outgoing::Request { body, .. } | Outgoing::Notice(body) => (body, false),
            Outgoing::Last(body) => (body, true),
        };
        if let Err(error) = write_message(&mut writer, &body) {
            tracing::debug!(%error, "The engine's input broke");
            if let Some(inner) = inner.upgrade() {
                inner.close();
            }
            break;
        }
        if last {
            break;
        }
    }
    outbox.abandon();
}

/// Read the engine's output until it ends, handing each answer to the
/// request waiting for it and each progress report to `on_progress`.
fn listen(mut reader: impl BufRead, inner: Weak<Inner>, on_progress: impl Fn(ProgressParams)) {
    loop {
        let body = match read_message(&mut reader) {
            Ok(Some(body)) => body,
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(%error, "The engine's output broke");
                break;
            }
        };
        let Some(inner) = inner.upgrade() else {
            return;
        };
        match Message::from_bytes(&body) {
            Ok(Message::Response(response)) => {
                let arto_lsp::RequestId::Number(id) = response.id else {
                    tracing::debug!(?response, "An answer to no request of ours");
                    continue;
                };
                if let Some(waiting) = inner.waiting().requests.remove(&id) {
                    let _ = waiting.send(response.into_result());
                }
            }
            Ok(Message::Notification(notification)) if notification.method == PROGRESS => {
                match serde_json::from_value(notification.params.unwrap_or_default()) {
                    Ok(params) => on_progress(params),
                    Err(error) => tracing::debug!(%error, "A progress report that does not parse"),
                }
            }
            Ok(other) => tracing::debug!(?other, "Ignoring a message from the engine"),
            Err(error) => tracing::debug!(%error, "A message from the engine that does not parse"),
        }
    }
    if let Some(inner) = inner.upgrade() {
        inner.close();
    }
}
