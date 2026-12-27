//! What the app serves to its own WebViews, and the protocol it serves it on.
//!
//! # Why a protocol of its own
//!
//! The obvious alternative, writing the stylesheet and the script straight
//! into each window's HTML, costs a megabyte of markup per window, cannot be
//! cached, and makes the sources unreadable in the developer tools. A URL
//! keeps all three.
//!
//! `dioxus://` would have been the natural origin, but Dioxus builds its own
//! asset handler after `Config` is consumed, so nothing can be added to it
//! from here. A protocol registered on the `Config` is a second origin, which
//! is why the responses carry `Access-Control-Allow-Origin` and why the icon
//! sprite is inlined into the document instead of being fetched: a
//! `<use href="…#id">` across origins is refused, and no CORS header changes
//! that.
//!
//! # The origin
//!
//! Windows' WebView2 cannot register a non-standard scheme, so wry rewrites
//! `{protocol}://` requests to `http://{protocol}.` and undoes the rewrite
//! before the handler sees them. The handler therefore reads one origin on
//! every platform, and only the URL written into the HTML differs.
//!
//! The host is `localhost` because of what that rewrite leaves behind: on
//! Windows these become plain `http://` requests, and a document Dioxus
//! serves from a secure origin refuses insecure subresources. Chromium counts
//! `*.localhost` as potentially trustworthy, so the stylesheet and the script
//! load rather than being blocked as mixed content. A host such as
//! `artoasset.assets` would be neither trustworthy nor obviously unresolvable.

mod frontend;
pub mod images;

use crate::config::Config as Preferences;
use dioxus::desktop::wry::http::{Request, Response};
use dioxus::desktop::wry::{RequestAsyncResponder, WebViewId};
use dioxus::desktop::Config;
use std::borrow::Cow;
use std::io::Read;

/// The scheme the app answers on.
///
/// Not `arto`: wry's Windows rewrite catches `http://{protocol}.*`, and with
/// `arto` that would take requests to real hosts such as `arto.app` with it.
const PROTOCOL: &str = "artoasset";

/// The origin the HTML asks for. See the module docs for the two shapes.
#[cfg(windows)]
const ORIGIN: &str = "http://artoasset.localhost";
#[cfg(not(windows))]
const ORIGIN: &str = "artoasset://localhost";

/// The path the reader's own stylesheet is asked for on. The one thing
/// served out of the configuration directory.
const CUSTOM_CSS_PATH: &str = "/custom.css";

/// The size past which the reader's stylesheet is not applied.
const MAX_STYLESHEET_BYTES: u64 = 1024 * 1024;

/// Answer requests for the frontend, for the images a document references
/// and for the reader's own stylesheet, on this configuration's windows.
///
/// Registered on the `Config` rather than through `use_asset_handler`, which
/// only exists after the first render — far too late for the stylesheet the
/// custom head asks for while the page is still parsing.
///
/// The asynchronous form, because some of what is served are files of
/// unknown size: an image is read on a thread of its own rather than on the
/// one the window is drawn on, and so is the reader's stylesheet.
pub fn with_asset_protocol(config: Config) -> Config {
    config.with_asynchronous_custom_protocol(
        PROTOCOL,
        |_id: WebViewId, request: Request<Vec<u8>>, responder: RequestAsyncResponder| {
            let path = request.uri().path().to_string();

            if let Some(segment) = path.strip_prefix("/img/") {
                // The id is hexadecimal; anything from the first dot on is the
                // extension the render put there for the reader's benefit.
                let id = segment.split('.').next().unwrap_or_default().to_string();
                // The image is its source's to give, which may take a round
                // trip; the window is not held up while it does.
                match tokio::runtime::Handle::try_current() {
                    Ok(runtime) => {
                        runtime
                            .spawn(async move { responder.respond(respond_with_image(&id).await) });
                    }
                    Err(error) => {
                        tracing::debug!(%error, "No runtime to fetch an image on");
                        responder.respond(not_found());
                    }
                }
                return;
            }

            if let Some(key) = path.strip_prefix("/builtin/model/") {
                let selected = crate::builtin::models::exposed(key);
                std::thread::spawn(move || responder.respond(respond_with_model(selected)));
                return;
            }
            if path == CUSTOM_CSS_PATH {
                std::thread::spawn(move || {
                    responder.respond(respond_with_stylesheet(&Preferences::custom_css_path()));
                });
                return;
            }
            responder.respond(respond(&path));
        },
    )
}

fn respond(path: &str) -> Response<Cow<'static, [u8]>> {
    let Some(file) = path.strip_prefix("/assets/").and_then(frontend::bundled) else {
        return not_found();
    };
    let Some(bytes) = frontend::bytes(file) else {
        return not_found();
    };

    Response::builder()
        .status(200)
        .header("Content-Type", file.mime)
        // The document is served from `dioxus://`, so every one of these
        // requests is cross-origin.
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", CACHE_CONTROL)
        .body(bytes)
        .expect("a response with a body and valid headers")
}

/// Answer with the image `id` stands for, if any render ever named it.
///
/// The bound is the one the rendering pipeline applies when it inlines an
/// image instead. It has to be repeated here because the file is only read
/// now: it may have grown, or been replaced by something that is not an
/// image at all, since the document was rendered.
async fn respond_with_image(id: &str) -> Response<Cow<'static, [u8]>> {
    let Some(image) = images::resolve(id) else {
        tracing::debug!(id, "Image was never registered by a render");
        return not_found();
    };

    let Some((media_type, bytes)) = image.fetch().await else {
        return not_found();
    };

    Response::builder()
        .status(200)
        .header("Content-Type", media_type)
        .header("Access-Control-Allow-Origin", "*")
        // The id changes when the file does, so what it names cannot.
        .header("Cache-Control", "public, max-age=31536000, immutable")
        .body(Cow::Owned(bytes))
        .expect("a response with a body and valid headers")
}

/// Answer with the reader's stylesheet at `path`, empty when there is none
/// to apply.
///
/// A response of its own rather than text written into the page, so that an
/// `@import` in it works. Never a 404: most readers have no such file, and
/// each window would report one.
fn respond_with_stylesheet(path: &std::path::Path) -> Response<Cow<'static, [u8]>> {
    let bytes = read_bounded(path, MAX_STYLESHEET_BYTES).unwrap_or_else(|error| {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(?path, %error, "The custom stylesheet is not applied");
        }
        Vec::new()
    });

    Response::builder()
        .status(200)
        .header("Content-Type", "text/css; charset=utf-8")
        .header("Access-Control-Allow-Origin", "*")
        // Saving the file has to reach the windows already open.
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(bytes))
        .expect("a response with a body and valid headers")
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(404)
        .header("Access-Control-Allow-Origin", "*")
        .body(Cow::Borrowed(&b""[..]))
        .expect("a response with a body and valid headers")
}

/// A release binary's bundle cannot change while it runs, and the URL carries
/// the version it was built from. A debug build reads the file on every
/// request, so that rebuilding the bundle and reloading a window is enough to
/// see the change.
#[cfg(not(debug_assertions))]
const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
#[cfg(debug_assertions)]
const CACHE_CONTROL: &str = "no-store";

/// The URL of one bundled file.
///
/// The app's version is in the query so that an upgrade cannot be answered
/// from the cache of the version before it — which matters because a release
/// answers with `immutable` and a year of freshness.
///
/// `ARTO_BUILD_VERSION`, not `CARGO_PKG_VERSION`: the workspace manifest says
/// `0.0.0` and only the release workflow patches it, so a Nix build (which
/// stamps the version through the environment instead) and every local
/// release build would otherwise share one query for every version they ever
/// have.
fn url(file: frontend::Bundled) -> String {
    format!(
        "{ORIGIN}/assets/{}?v={}",
        file.name,
        env!("ARTO_BUILD_VERSION")
    )
}

/// The URL of the module every window imports.
pub fn main_script_url() -> String {
    url(frontend::MAIN_SCRIPT)
}

/// Where a rendered document points at the images the app serves for it.
pub fn image_base_url() -> String {
    format!("{ORIGIN}/img")
}

/// The `<head>` markup every window starts with, for
/// `Config::with_custom_head`: the main stylesheet, the reader's own after
/// it, and the frontend's words for the interface locale.
///
/// Kept as static head markup on purpose. `document::Stylesheet {}` would be
/// the idiomatic rsx form, but it is inserted by the runtime after the first
/// render, so the window would paint unstyled for a moment on every open.
/// Head markup is parsed with the page and applies before anything shows.
pub fn main_head() -> String {
    // Linked whether or not the file exists, so that creating it has a link
    // to reload.
    format!(
        r#"<link rel="stylesheet" href="{}"><link id="arto-custom-css" rel="stylesheet" href="{ORIGIN}{CUSTOM_CSS_PATH}?r=0">{}"#,
        url(frontend::MAIN_STYLE),
        crate::i18n::frontend_catalog(),
    )
}

/// The mark the welcome page opens with, drawn for a light and for a dark canvas.
///
/// The page carries both and the stylesheet shows the one the theme calls
/// for: `prefers-color-scheme` answers for the system, and the theme here is
/// the reader's own setting.
///
/// Encoded once each — the welcome page redraws on every keystroke in its field,
/// and these bytes never change.
pub fn welcome_mark_data_url(dark: bool) -> &'static str {
    static LIGHT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        data_url(
            "image/png",
            include_bytes!("../assets/arto-header-welcome-light.png"),
        )
    });
    static DARK: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        data_url(
            "image/png",
            include_bytes!("../assets/arto-header-welcome-dark.png"),
        )
    });

    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

/// The app icon, for the About section of the preferences.
///
/// Encoded once: the section re-renders on every configuration change, and the
/// icon it shows is the same 31 KB either way.
pub fn app_icon_data_url() -> &'static str {
    static ICON: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| data_url("image/png", crate::window::icon::APP_ICON_PNG));
    &ICON
}

/// The icon sprite, inlined into every window's document.
///
/// Not served from the protocol: `<use href="…#id">` is same-origin only, so
/// a sprite behind a second origin would leave every icon blank, with nothing
/// reported anywhere.
pub fn icon_sprite() -> &'static str {
    include_str!("../assets/frontend/icons/tabler-sprite.svg")
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine as _;
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn respond_with_model(path: Option<std::path::PathBuf>) -> Response<Cow<'static, [u8]>> {
    let Some(bytes) = path.and_then(|path| {
        if path.metadata().ok()?.len() > crate::builtin::models::MAX_WEBGPU_MODEL_BYTES {
            return None;
        }
        read_bounded(&path, crate::builtin::models::MAX_WEBGPU_MODEL_BYTES)
            .inspect_err(|error| tracing::debug!(?path, %error, "Model could not be read"))
            .ok()
    }) else {
        return not_found();
    };
    Response::builder()
        .status(200)
        .header("Content-Type", "application/octet-stream")
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(bytes))
        .expect("valid model response")
}

/// The whole of the file at `path`, unless it is longer than `max_size`.
fn read_bounded(path: &std::path::Path, max_size: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;

    let mut bytes = Vec::new();
    file.take(max_size + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_size {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            format!("over the {max_size} byte limit"),
        ));
    }
    Ok(bytes)
}

#[cfg(any(not(all(target_os = "macos", target_arch = "aarch64")), test))]
pub(crate) fn builtin_model_url(key: &str) -> String {
    format!("{ORIGIN}/builtin/model/{key}")
}
#[cfg(any(not(all(target_os = "macos", target_arch = "aarch64")), test))]
pub(crate) fn translation_compat_wasm_url() -> String {
    url(frontend::TRANSLATION_COMPAT_WASM)
}
#[cfg(any(not(all(target_os = "macos", target_arch = "aarch64")), test))]
pub(crate) fn translation_wasm_url() -> String {
    url(frontend::TRANSLATION_WASM)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A request for anything but a bundled file is refused rather than
    /// answered from the filesystem.
    #[test]
    fn the_protocol_serves_the_bundle_and_nothing_else() {
        assert_eq!(respond("/assets/main.css").status(), 200);
        assert_eq!(respond("/assets/main.js").status(), 200);
        assert_eq!(respond("/assets/../../etc/passwd").status(), 404);
        assert_eq!(respond("/etc/passwd").status(), 404);
        assert_eq!(respond("/assets/").status(), 404);
    }

    /// The registry, not the path in the URL, is what decides that an image
    /// may be read: an id no render handed over names nothing.
    #[tokio::test]
    async fn an_image_nobody_registered_is_refused() {
        assert_eq!(respond_with_image("0123456789abcdef").await.status(), 404);
        assert_eq!(respond_with_image("").await.status(), 404);
    }

    /// The extension is for whoever reads the URL; the id alone resolves it.
    #[tokio::test]
    async fn a_registered_image_is_served_under_its_extension() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("hero.png");
        std::fs::write(&path, [0x89, 0x50, 0x4E, 0x47]).unwrap();

        images::register(
            &arto_types::Location::from(dir.path().join("doc.md")),
            vec![arto_markdown::DeferredImage {
                id: "testserved".to_string(),
                path,
                mime: "image/png",
            }],
        );

        let response = respond_with_image("testserved").await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["Content-Type"], "image/png");
        assert_eq!(response.body().as_ref(), [0x89, 0x50, 0x4E, 0x47]);
    }

    #[test]
    fn the_reader_stylesheet_is_linked_after_the_app_stylesheet() {
        let head = main_head();
        let app = head.find("main.css").unwrap();
        let reader = head.find(&format!(r#"href="{ORIGIN}/custom.css"#)).unwrap();
        assert!(app < reader, "{head}");
        assert!(head.contains(r#"id="arto-custom-css""#), "{head}");
    }

    #[test]
    fn the_reader_stylesheet_is_served_as_it_was_written() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("custom.css");
        std::fs::write(
            &path,
            "/* 見出し */\n@import \"https://example.com/a.css\";\n",
        )
        .unwrap();

        let response = respond_with_stylesheet(&path);

        assert_eq!(response.status(), 200);
        assert_eq!(
            response.headers()["Content-Type"],
            "text/css; charset=utf-8"
        );
        assert_eq!(response.headers()["Access-Control-Allow-Origin"], "*");
        assert_eq!(
            response.body().as_ref(),
            std::fs::read(&path).unwrap().as_slice()
        );
    }

    #[test]
    fn the_reader_stylesheet_is_never_cached() {
        let dir = tempfile::TempDir::new().unwrap();

        let response = respond_with_stylesheet(&dir.path().join("custom.css"));

        assert_eq!(response.headers()["Cache-Control"], "no-store");
    }

    #[test]
    fn a_missing_stylesheet_is_served_empty() {
        let dir = tempfile::TempDir::new().unwrap();

        let response = respond_with_stylesheet(&dir.path().join("custom.css"));

        assert_eq!(response.status(), 200);
        assert!(response.body().is_empty());
    }

    #[test]
    fn an_unreadable_stylesheet_is_served_empty() {
        let dir = tempfile::TempDir::new().unwrap();

        // A directory where the file should be exists but cannot be read.
        let response = respond_with_stylesheet(dir.path());

        assert_eq!(response.status(), 200);
        assert!(response.body().is_empty());
    }

    #[test]
    fn an_oversized_stylesheet_is_served_empty() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("custom.css");
        let limit = usize::try_from(MAX_STYLESHEET_BYTES).unwrap();

        std::fs::write(&path, vec![b' '; limit]).unwrap();
        assert_eq!(respond_with_stylesheet(&path).body().len(), limit);

        std::fs::write(&path, vec![b' '; limit + 1]).unwrap();
        assert!(respond_with_stylesheet(&path).body().is_empty());
    }

    #[test]
    fn the_stylesheet_is_asked_for_over_the_protocol() {
        let head = main_head();
        assert!(head.contains(ORIGIN), "{head}");
        assert!(head.contains("main.css"), "{head}");
    }
}
