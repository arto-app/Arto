//! One app-wide queue, served by a living window on the UI thread.
//!
//! The window holding the receiver is the host; when it closes another window
//! takes the receiver. Callers on Tokio workers never touch the WebView.

use super::{Error, Task};
use dioxus::document;
use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Mutex};

struct Request {
    model: PathBuf,
    task: Task,
    texts: Vec<String>,
    reply: oneshot::Sender<Result<Vec<String>, Error>>,
}
struct Broker {
    sender: mpsc::Sender<Request>,
    receiver: Mutex<mpsc::Receiver<Request>>,
}
static BROKER: LazyLock<Broker> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::channel(32);
    Broker {
        sender,
        receiver: Mutex::new(receiver),
    }
});

pub(super) async fn complete(
    model: PathBuf,
    task: Task,
    texts: Vec<String>,
    timeout: Duration,
) -> Result<Vec<String>, Error> {
    let (reply, result) = oneshot::channel();
    let request = Request {
        model,
        task,
        texts,
        reply,
    };
    tokio::time::timeout(timeout, async {
        BROKER
            .sender
            .send(request)
            .await
            .map_err(|_| Error::HostUnavailable)?;
        result.await.map_err(|_| Error::HostUnavailable)?
    })
    .await
    .map_err(|_| Error::Runtime("The translation timed out".to_string()))?
}

#[derive(Deserialize)]
struct Response {
    texts: Option<Vec<String>>,
    error: Option<String>,
}

pub(super) fn use_host() {
    use_future(|| async {
        let mut receiver = BROKER.receiver.lock().await;
        let context = dioxus::desktop::window();
        let weak = std::rc::Rc::downgrade(&context);
        drop(context);
        let script = crate::assets::main_script_url();
        // The module and its engine belong to this host's WebView, and are
        // disposed when that host leaves the queue rather than left on its GPU.
        let _host = HostGuard {
            desktop: weak.clone(),
            script: script.clone(),
        };
        let mut used = false;
        loop {
            let message = tokio::time::timeout(Duration::from_secs(120), receiver.recv()).await;
            let mut request = match message {
                Ok(Some(request)) => request,
                Ok(None) => break,
                Err(_) if !used => continue,
                Err(_) => {
                    used = false;
                    let Some(desktop) = weak.upgrade() else {
                        break;
                    };
                    let _awake = Awake::new(&desktop);
                    let mut eval = document::eval(&format!("(async () => {{ const m = await import({}); await m.disposeBuiltin(); dioxus.send(true); }})()", json!(script)));
                    let _ = eval.recv::<bool>().await;
                    continue;
                }
            };
            if request.reply.is_closed() {
                continue;
            }
            let Some(desktop) = weak.upgrade() else {
                let _ = request.reply.send(Err(Error::HostUnavailable));
                break;
            };
            used = true;
            let _awake = Awake::new(&desktop);
            let key = super::models::expose(request.model.clone());
            let mut payload = json!({
                "texts": request.texts,
                "modelUrl": crate::assets::builtin_model_url(&key),
                "contextLength": request.task.context(),
                "wasmUrl": crate::assets::translation_wasm_url(),
                "compatWasmUrl": crate::assets::translation_compat_wasm_url(),
            });
            match &request.task {
                Task::Translate(direction) => payload["direction"] = json!(direction),
                Task::Chat { system, .. } => payload["system"] = json!(system),
            }
            let mut eval = document::eval(&format!(
                "(async () => {{ try {{ const m = await import({}); dioxus.send(await m.completeBuiltin({payload})); }} catch (e) {{ dioxus.send({{ error: String(e) }}); }} }})()",
                json!(script),
            ));
            let response = tokio::select! {
                response = eval.recv::<Response>() => Some(response),
                _ = request.reply.closed() => None,
            };
            match response {
                Some(response) => {
                    let result = response
                        .map_err(|error| Error::Runtime(error.to_string()))
                        .and_then(|response| {
                            if let Some(error) = response.error {
                                Err(Error::Runtime(error))
                            } else {
                                response.texts.ok_or(Error::InvalidOutput)
                            }
                        });
                    let _ = request.reply.send(result);
                }
                None => {
                    // Wait for cancellation to settle before handing the same GPU
                    // engine another job, including jobs from another window.
                    let mut cancel = document::eval(&format!(
                        "(async () => {{ const m = await import({}); await m.cancelBuiltin(); dioxus.send(true); }})()", json!(script)
                    ));
                    let _ = cancel.recv::<bool>().await;
                }
            }
        }
    });
}

struct HostGuard {
    desktop: dioxus::desktop::WeakDesktopContext,
    script: String,
}
impl Drop for HostGuard {
    fn drop(&mut self) {
        let Some(desktop) = self.desktop.upgrade() else {
            return;
        };
        let _ = desktop.webview.evaluate_script(&format!(
            "import({}).then(m => m.disposeBuiltin()).catch(() => {{}})",
            json!(self.script)
        ));
    }
}

/// WKWebView otherwise suspends workers when its window is hidden. Restore
/// its previous scheduling policy when no translation is running.
struct Awake {
    #[cfg(target_os = "macos")]
    preferences: objc2::rc::Retained<objc2::runtime::AnyObject>,
    #[cfg(target_os = "macos")]
    previous: isize,
}
impl Awake {
    fn new(_desktop: &dioxus::desktop::DesktopService) -> Self {
        #[cfg(target_os = "macos")]
        {
            use dioxus::desktop::wry::WebViewExtMacOS;
            use objc2::{msg_send, sel};
            let webview = _desktop.webview.webview();
            // All objects are accessed on the UI thread, and the selector is
            // checked because this policy was added in macOS 14.
            unsafe {
                let configuration: *mut objc2::runtime::AnyObject =
                    msg_send![&*webview, configuration];
                let preferences: *mut objc2::runtime::AnyObject =
                    msg_send![configuration, preferences];
                let preferences =
                    objc2::rc::Retained::retain(preferences).expect("WKWebView has preferences");
                let supported: bool = msg_send![&*preferences, respondsToSelector: sel!(setInactiveSchedulingPolicy:)];
                let previous: isize = if supported {
                    msg_send![&*preferences, inactiveSchedulingPolicy]
                } else {
                    -1
                };
                if supported {
                    let _: () = msg_send![&*preferences, setInactiveSchedulingPolicy: 2_isize];
                }
                Self {
                    preferences,
                    previous,
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        Self {}
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.previous >= 0 {
            unsafe {
                let _: () = objc2::msg_send![&*self.preferences, setInactiveSchedulingPolicy: self.previous];
            }
        }
    }
}
