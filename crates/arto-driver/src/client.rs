use crate::protocol::*;
use arto_lsp::{
    read_message, write_message, Message, Notification, Request, ResponseError, MAX_BODY_BYTES,
};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// How long a request waits for its answer.
///
/// A driver that stops answering would otherwise hold whatever is waiting on
/// it — a document the reader opened, a folder they expanded — for good.
/// Long enough for a slow source to answer a large document.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClientError {
    /// The driver answered with an error.
    #[error("{0}")]
    Refused(ResponseError),
    /// The driver is gone, or its output stopped making sense.
    #[error("the driver is no longer running")]
    Disconnected,
    #[error("the driver did not answer in time")]
    TimedOut,
    /// The request is larger than a driver reads; it was not sent.
    #[error("the request is too large to send to the driver")]
    TooLarge,
    /// What the driver answered is not what the method returns.
    #[error("the driver answered something unexpected: {0}")]
    Malformed(String),
}

impl ClientError {
    /// Whether the reader has to sign in before the source will answer.
    pub fn is_sign_in_required(&self) -> bool {
        matches!(self, Self::Refused(error) if error.code == SIGN_IN_REQUIRED)
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Refused(error) if error.code == NOT_FOUND)
    }
}

type Answer = Result<Value, ResponseError>;

/// The requests waiting for an answer, and whether one can still come.
///
/// One lock for both, so a request cannot be registered after the session
/// ended and then wait out its whole timeout for an answer nothing will
/// deliver.
#[derive(Default)]
struct Waiting {
    open: bool,
    requests: HashMap<i64, mpsc::Sender<Answer>>,
}

enum Outgoing {
    Body(Vec<u8>),
    /// Close the driver's input, after whatever was sent before.
    Close,
}

struct Inner {
    /// What the writer thread is to do. Writing happens there, never on a
    /// caller's thread: a driver that stops reading fills the pipe, and a
    /// write into a full pipe blocks with no timeout of its own.
    outbox: mpsc::Sender<Outgoing>,
    waiting: Mutex<Waiting>,
    next_id: AtomicI64,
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
}

/// Arto's side of a session with one driver.
///
/// Every method blocks until the driver answers, [`REQUEST_TIMEOUT`]
/// passes, or the driver goes away; call it off any thread that must not
/// wait. Requests from several threads may be outstanding at once.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    /// Talk to a driver whose output is `reader` and whose input is
    /// `writer`. `on_changed` is called, on a thread of the client's own,
    /// for every [`CHANGED`] the driver sends; it may call the client.
    pub fn connect(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
        on_changed: impl Fn(ChangedParams) + Send + 'static,
    ) -> Self {
        let (outbox, bodies) = mpsc::channel();
        let inner = Arc::new(Inner {
            outbox,
            waiting: Mutex::new(Waiting {
                open: true,
                ..Waiting::default()
            }),
            next_id: AtomicI64::new(1),
        });
        // Changes are handed to a thread of their own so that a callback
        // asking the driver again does not wait on the thread that would
        // deliver its answer.
        let (changed, changes) = mpsc::channel();
        spawn("arto-driver-changes", move || {
            for change in changes {
                on_changed(change);
            }
        });
        let writing = Arc::downgrade(&inner);
        spawn("arto-driver-writer", move || {
            write_all(writer, bodies, writing)
        });
        let listening = Arc::downgrade(&inner);
        spawn("arto-driver-reader", move || {
            listen(reader, listening, changed)
        });
        Self { inner }
    }

    pub fn initialize(&self, settings: Value) -> Result<InitializeResult, ClientError> {
        self.call(
            INITIALIZE,
            InitializeParams {
                protocol_version: PROTOCOL_VERSION,
                settings,
            },
        )
    }

    pub fn children(&self, key: &str) -> Result<Vec<Entry>, ClientError> {
        let result: ChildrenResult = self.call(CHILDREN, KeyParams { key: key.into() })?;
        Ok(result.entries)
    }

    pub fn read(&self, key: &str) -> Result<ReadResult, ClientError> {
        self.call(READ, KeyParams { key: key.into() })
    }

    /// The file the document `from` names as `target`. Ask only a driver
    /// whose [`Capabilities::fetch`] is set.
    pub fn fetch(&self, from: &str, target: &str) -> Result<Fetched, ClientError> {
        let result: FetchResult = self.call(
            FETCH,
            FetchParams {
                from: from.into(),
                target: target.into(),
            },
        )?;
        let bytes = BASE64
            .decode(result.data)
            .map_err(|error| ClientError::Malformed(error.to_string()))?;
        Ok(Fetched {
            media_type: result.media_type,
            bytes,
        })
    }

    /// The documents of the source that match `query`. Ask only a driver
    /// whose [`Capabilities::search`] is set.
    pub fn search(&self, query: &str, limit: u32) -> Result<Vec<Entry>, ClientError> {
        let result: SearchResult = self.call(
            SEARCH,
            SearchParams {
                query: query.into(),
                limit,
            },
        )?;
        Ok(result.entries)
    }

    pub fn resolve(&self, from: &str, target: &str) -> Result<Option<String>, ClientError> {
        let result: ResolveResult = self.call(
            RESOLVE,
            ResolveParams {
                from: from.into(),
                target: target.into(),
            },
        )?;
        Ok(result.key)
    }

    /// End the session: say `exit`, then close the driver's input. The
    /// driver is expected to exit; a driver that does not is the caller's
    /// to stop. Requests still waiting, and any made after, fail as
    /// disconnected.
    pub fn exit(&self) {
        let _ = self.send(&Notification::new(EXIT, None).into());
        let _ = self.inner.outbox.send(Outgoing::Close);
        self.inner.close();
    }

    fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, ClientError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let params = serde_json::to_value(params)
            .map_err(|error| ClientError::Malformed(error.to_string()))?;
        let (answered, answer) = mpsc::channel();
        {
            let mut waiting = self.inner.waiting();
            if !waiting.open {
                return Err(ClientError::Disconnected);
            }
            waiting.requests.insert(id, answered);
        }
        if let Err(error) = self.send(&Request::new(id, method, Some(params)).into()) {
            self.inner.waiting().requests.remove(&id);
            return Err(error);
        }
        let outcome = match answer.recv_timeout(REQUEST_TIMEOUT) {
            Ok(outcome) => outcome,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.inner.waiting().requests.remove(&id);
                return Err(ClientError::TimedOut);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ClientError::Disconnected),
        };
        let value = outcome.map_err(ClientError::Refused)?;
        serde_json::from_value(value).map_err(|error| ClientError::Malformed(error.to_string()))
    }

    fn send(&self, message: &Message) -> Result<(), ClientError> {
        let body = message
            .to_bytes()
            .map_err(|error| ClientError::Malformed(error.to_string()))?;
        // A driver ends the session over a message past the framing's limit,
        // so the one request is refused here instead.
        if body.len() > MAX_BODY_BYTES {
            return Err(ClientError::TooLarge);
        }
        self.inner
            .outbox
            .send(Outgoing::Body(body))
            .map_err(|_| ClientError::Disconnected)
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .expect("spawning a thread only fails when the system is out of resources");
}

/// Write each body to the driver's input, until the session is closed, the
/// client is dropped or the input breaks.
fn write_all(mut writer: impl Write, outgoing: mpsc::Receiver<Outgoing>, inner: Weak<Inner>) {
    for next in outgoing {
        let Outgoing::Body(body) = next else {
            return;
        };
        if let Err(error) = write_message(&mut writer, &body) {
            tracing::debug!(%error, "The driver's input broke");
            if let Some(inner) = inner.upgrade() {
                inner.close();
            }
            return;
        }
    }
}

/// Read the driver's output until it ends, handing each answer to the
/// request waiting for it and each change to `changed`.
fn listen(mut reader: impl BufRead, inner: Weak<Inner>, changed: mpsc::Sender<ChangedParams>) {
    loop {
        let body = match read_message(&mut reader) {
            Ok(Some(body)) => body,
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(%error, "The driver's output broke");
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
            Ok(Message::Notification(notification)) if notification.method == CHANGED => {
                match serde_json::from_value(notification.params.unwrap_or_default()) {
                    Ok(params) => {
                        let _ = changed.send(params);
                    }
                    Err(error) => tracing::debug!(%error, "A change notice that does not parse"),
                }
            }
            Ok(other) => tracing::debug!(?other, "Ignoring a message from the driver"),
            Err(error) => tracing::debug!(%error, "A message from the driver that does not parse"),
        }
    }
    if let Some(inner) = inner.upgrade() {
        inner.close();
    }
}
