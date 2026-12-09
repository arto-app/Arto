use crate::protocol::*;
use arto_lsp::{
    read_message, write_message, ErrorCode, Message, Notification, Outcome, Request, RequestId,
    Response, ResponseError, MAX_BODY_BYTES,
};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

/// What a driver answers. [`serve`] calls it one request at a time, in the
/// order they arrive.
pub trait Driver {
    /// Get ready to serve the source `settings` names. `notifier` stays
    /// usable for the whole session, from any thread, for telling Arto when
    /// something changed.
    fn initialize(
        &mut self,
        settings: Value,
        notifier: Notifier,
    ) -> Result<InitializeResult, DriverError>;

    /// The entries directly under `key`, in the order the source shows them.
    fn children(&mut self, key: &str) -> Result<Vec<Entry>, DriverError>;

    /// The document `key` names.
    fn read(&mut self, key: &str) -> Result<ReadResult, DriverError>;

    /// The key a link written in the document `from` leads to, or `None`
    /// when it leads nowhere in the source.
    fn resolve(&mut self, from: &str, target: &str) -> Result<Option<String>, DriverError>;

    /// The file the document `from` names as `target`, such as an image.
    /// Arto asks only a driver whose [`Capabilities::fetch`] is set.
    fn fetch(&mut self, from: &str, target: &str) -> Result<Fetched, DriverError> {
        let _ = (from, target);
        Err(DriverError::not_found("this source serves no files"))
    }

    /// The documents of the whole source that match `query`, best first, at
    /// most `limit`. Arto asks only a driver whose [`Capabilities::search`]
    /// is set.
    fn search(&mut self, query: &str, limit: u32) -> Result<Vec<Entry>, DriverError> {
        let _ = (query, limit);
        Ok(Vec::new())
    }
}

/// Why a driver could not answer, in words Arto shows the reader.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DriverError {
    pub code: i64,
    pub message: String,
}

impl DriverError {
    /// The reader has to sign in first; `message` says how.
    pub fn sign_in_required(message: impl Into<String>) -> Self {
        Self {
            code: SIGN_IN_REQUIRED,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: NOT_FOUND,
            message: message.into(),
        }
    }

    /// Anything else: the source refused, the network failed.
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::InternalError as i64,
            message: message.into(),
        }
    }
}

type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

/// Sends Arto what the driver learns on its own, between requests.
#[derive(Clone)]
pub struct Notifier {
    writer: SharedWriter,
}

impl Notifier {
    /// Tell Arto the answers for `keys` may be out of date; no keys means
    /// any answer may be. Keys too many to send in one message are sent as
    /// no keys, which says the same and more.
    pub fn changed(&self, keys: Vec<String>) -> std::io::Result<()> {
        let message = changed_message(keys)?;
        let message = if message.to_bytes()?.len() <= MAX_BODY_BYTES {
            message
        } else {
            changed_message(Vec::new())?
        };
        send(&self.writer, &message)
    }
}

fn changed_message(keys: Vec<String>) -> std::io::Result<Message> {
    let params = serde_json::to_value(ChangedParams { keys })?;
    Ok(Notification::new(CHANGED, Some(params)).into())
}

fn send(writer: &SharedWriter, message: &Message) -> std::io::Result<()> {
    let body = message.to_bytes()?;
    // A poisoned lock means another writer panicked mid-message; the
    // stream is past saving either way, and the next read ends the session.
    let mut writer = writer
        .lock()
        .map_err(|_| std::io::Error::other("the output is poisoned"))?;
    write_message(&mut *writer, &body)
}

/// Answer Arto's requests on `reader` and `writer` until it says `exit` or
/// closes the input. Returns the error that broke the stream, if one did.
pub fn serve<D: Driver>(
    mut driver: D,
    mut reader: impl BufRead,
    writer: impl Write + Send + 'static,
) -> std::io::Result<()> {
    let writer: SharedWriter = Arc::new(Mutex::new(Box::new(writer)));
    let mut initialized = false;
    while let Some(body) = read_message(&mut reader)? {
        let message = match Message::from_bytes(&body) {
            Ok(message) => message,
            Err(error) => {
                let refusal = ResponseError::new(ErrorCode::ParseError, error.to_string());
                send(&writer, &Response::error(RequestId::Null, refusal).into())?;
                continue;
            }
        };
        match message {
            Message::Request(request) => {
                let id = request.id.clone();
                let initializing = request.method == INITIALIZE;
                let outcome = if !initialized && request.method != INITIALIZE {
                    Err(ResponseError::new(
                        ErrorCode::ServerNotInitialized,
                        "initialize comes first",
                    ))
                } else if initialized && request.method == INITIALIZE {
                    Err(ResponseError::new(
                        ErrorCode::InvalidRequest,
                        "the session is already initialized",
                    ))
                } else {
                    let notifier = Notifier {
                        writer: writer.clone(),
                    };
                    dispatch(&mut driver, request, notifier)
                };
                let response = match outcome {
                    Ok(result) => Response::result(id, result),
                    Err(error) => Response::error(id, error),
                };
                let response = fitting(response)?;
                // Initialized only once Arto is told so: an answer replaced by
                // an error leaves Arto free to try again.
                initialized |= initializing && matches!(response.outcome, Outcome::Result(_));
                send(&writer, &response.into())?;
            }
            Message::Notification(notification) if notification.method == EXIT => break,
            Message::Notification(_) | Message::Response(_) => {}
        }
    }
    Ok(())
}

/// `response`, or an error in its place when it is larger than Arto reads.
///
/// Arto ends a session whose peer sends a message past the framing's limit,
/// since a length it will not read leaves it nowhere to resume from. Refusing
/// the one answer keeps the session, and every other request in it, alive.
fn fitting(response: Response) -> std::io::Result<Response> {
    if Message::from(response.clone()).to_bytes()?.len() <= MAX_BODY_BYTES {
        return Ok(response);
    }
    let refusal = DriverError::failed(format!(
        "the answer is larger than the {MAX_BODY_BYTES} bytes Arto reads"
    ));
    Ok(Response::error(
        response.id,
        ResponseError {
            code: refusal.code,
            message: refusal.message,
            data: None,
        },
    ))
}

fn dispatch<D: Driver>(
    driver: &mut D,
    request: Request,
    notifier: Notifier,
) -> Result<Value, ResponseError> {
    match request.method.as_str() {
        INITIALIZE => {
            let params: InitializeParams = params(request.params)?;
            if params.protocol_version != PROTOCOL_VERSION {
                return Err(ResponseError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "this driver speaks protocol {PROTOCOL_VERSION}, not {}",
                        params.protocol_version
                    ),
                ));
            }
            answer(driver.initialize(params.settings, notifier))
        }
        CHILDREN => {
            let params: KeyParams = params(request.params)?;
            answer(
                driver
                    .children(&params.key)
                    .map(|entries| ChildrenResult { entries }),
            )
        }
        READ => {
            let params: KeyParams = params(request.params)?;
            answer(driver.read(&params.key))
        }
        RESOLVE => {
            let params: ResolveParams = params(request.params)?;
            answer(
                driver
                    .resolve(&params.from, &params.target)
                    .map(|key| ResolveResult { key }),
            )
        }
        FETCH => {
            let params: FetchParams = params(request.params)?;
            answer(
                driver
                    .fetch(&params.from, &params.target)
                    .map(|fetched| FetchResult {
                        media_type: fetched.media_type,
                        data: BASE64.encode(fetched.bytes),
                    }),
            )
        }
        SEARCH => {
            let params: SearchParams = params(request.params)?;
            answer(
                driver
                    .search(&params.query, params.limit)
                    .map(|entries| SearchResult { entries }),
            )
        }
        method => Err(ResponseError::new(
            ErrorCode::MethodNotFound,
            format!("no method {method}"),
        )),
    }
}

fn params<P: DeserializeOwned>(params: Option<Value>) -> Result<P, ResponseError> {
    serde_json::from_value(params.unwrap_or(Value::Null))
        .map_err(|error| ResponseError::new(ErrorCode::InvalidParams, error.to_string()))
}

fn answer<R: Serialize>(outcome: Result<R, DriverError>) -> Result<Value, ResponseError> {
    let result = outcome.map_err(|error| ResponseError {
        code: error.code,
        message: error.message,
        data: None,
    })?;
    serde_json::to_value(result)
        .map_err(|error| ResponseError::new(ErrorCode::InternalError, error.to_string()))
}
