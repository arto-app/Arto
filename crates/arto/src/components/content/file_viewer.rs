mod task_ticks;
mod viewer_window_bridge;

use arto_types::Location;
use dioxus::prelude::*;
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::context_menu::ContextMenuData;
use super::context_menu_state::{open_context_menu, ContentContextMenuState};
use super::file_error_view::FileErrorView;
use crate::baselines::Change;
use crate::config::CONFIG;
use crate::document_link::{open_document_link, scroll_to_heading_js, LinkOpen};
use crate::highlights::page::{show_js, take_up, use_page_highlights};
use crate::lenses::RenderedSource;
use crate::markdown::render_to_html_with_toc;
use crate::scroll_anchor::ScrollAnchor;
use crate::sources::{Revision, Text};
use crate::state::{AppState, DocumentContent, Unreadable};
use crate::utils::page_runtime::once_arto_has;
use crate::watcher::{use_watch, FILE_WATCHER};
use task_ticks::use_task_ticks;
use viewer_window_bridge::use_viewer_window_bridge;

/// Data structure for markdown link clicks from JavaScript
#[derive(Serialize, Deserialize)]
struct LinkClickData {
    path: String,
    button: u32,
    /// Where the reader was when they clicked, so that going back lands there
    scroll_anchor: ScrollAnchor,
}

/// A request from the page for the document a link points at, to preview it.
#[derive(Deserialize)]
struct LinkPreviewRequest {
    /// Which request this is; the page drops answers to any but its latest.
    seq: u64,
    /// The link as written in the document on screen.
    link: String,
}

/// Mouse button constants
const LEFT_CLICK: u32 = 0;
const MIDDLE_CLICK: u32 = 1;

/// Jump to the top of a document that has just been replaced.
///
/// It goes through the renderer rather than scrolling `.content` directly so
/// that a destination still being held from the previous document is given up
/// (see `frontend/src/scroll-destination.ts`); the raw scroll is the fallback
/// for the moment before the renderer module has finished loading.
const SCROLL_RESET_JS: &str = "if (window.Arto?.scroll?.reset) { window.Arto.scroll.reset(); } \
     else { document.querySelector('.content')?.scrollTo(0, 0); }";

/// The directory relative links in `file` resolve against.
fn base_dir_of(file: &Path) -> PathBuf {
    file.parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `location` is a `ReadSignal` so the hooks below re-run when the parent
/// passes a different document: reading it inside an effect subscribes the effect, which
/// is what `use_reactive!` used to emulate for a plain value.
///
/// `unreadable` is why the document cannot be shown, when it cannot; the page
/// then says so in place of the document.
#[component]
pub fn FileViewer(
    location: ReadSignal<Location>,
    unreadable: ReadSignal<Option<Unreadable>>,
) -> Element {
    let state = use_context::<AppState>();
    let html = use_signal(String::new);
    // The document whose HTML `html` holds, set in the same breath, so the page
    // can tell a document that has arrived from one still being read: the
    // ready reporter waits for it before asking for a render.
    let loaded = use_signal(|| None::<Location>);
    // What the file was when it was last read, whether or not it could be.
    let read_as = use_hook(|| CopyValue::new(None::<Revision>));

    // Setup component hooks
    use_file_loader(location, html, loaded, read_as, state);
    use_file_watcher(location, unreadable, read_as, state);
    use_changes_on_config(state);
    use_link_click_handler(location, state);
    use_link_preview_handler(location);
    use_task_ticks(state);
    use_viewer_window_bridge(state);
    use_clipboard_handlers();
    use_context_menu_handler(location);
    use_page_highlights(location, state);
    // A page that is gone has no source; the lens following it closes. It
    // has also been read: the window closed on it, or the welcome page took
    // its place.
    use_drop(move || {
        state.keep_read_version(crate::baselines::Moment::Left);
        let mut source = state.rendered_source;
        if let Ok(mut rendered) = source.try_write() {
            *rendered = None;
        };
        let mut profile = state.reading_profile;
        if let Ok(mut profile) = profile.try_write() {
            *profile = None;
        };
        // Nor has it highlights, which the contents would otherwise go on
        // listing.
        let mut highlights = state.highlights;
        if let Ok(mut kept) = highlights.try_write() {
            kept.clear();
        };
    });

    // The render the page shows, which lenses check the blocks they are
    // offered against: right after a re-render the page may briefly still
    // hold the previous one.
    let generation = state
        .rendered_source
        .read()
        .as_ref()
        .map(|rendered| rendered.generation.to_string());

    // A saved preference changes only this attribute: the article's inner
    // HTML is not rendered again, so the text is reset in place and the
    // reader stays where they were.
    let typography = use_memo(move || {
        let _ = state.config_revision.read();
        CONFIG.read().typography.css_declarations()
    });

    rsx! {
        if let Some(reason) = unreadable() {
            FileErrorView {
                filename: crate::sources::name(&location.read())
                    .unwrap_or_else(|| t!("content.unknown_file").to_string()),
                path: location.read().to_string(),
                reason,
            }
        }
        div {
            class: "markdown-viewer",
            // Out of sight rather than taken away: the hooks above set the
            // page up once, on the elements that are here.
            hidden: unreadable.read().is_some(),
            class: if *state.content_full_width.read() { "full-width" },
            style: "{typography}",
            article {
                class: "markdown-body",
                // The root carries the interface's language; the document's
                // is unknown, and inheriting `ja` would draw a Chinese
                // document's Han characters with Japanese glyphs.
                lang: "",
                "data-render-generation": generation,
                "data-arto-loaded": loaded.read().as_ref().map(|location| location.to_string()),
                dangerous_inner_html: "{html}"
            }
            // Where the marks of what changed since last read are drawn,
            // beside the page rather than in it: a table or a code block
            // clips anything drawn outside it. Rendered here, not by the page,
            // so it is not a stranger among the elements this component owns;
            // `frontend/src/changes.ts` fills it.
            div { "data-arto-change-marks": "true", "aria-hidden": "true" }
            // Context menu is rendered at App level to avoid re-rendering content
        }
    }
}

/// Hook to load and render file content
fn use_file_loader(
    location: ReadSignal<Location>,
    html: Signal<String>,
    loaded: Signal<Option<Location>>,
    mut read_as: CopyValue<Option<Revision>>,
    mut state: AppState,
) {
    let turns = use_hook(LoadTurns::default);
    // Where the reader was in a document that then could not be read. The error
    // page is short, so by the next read the window is at the top of it.
    let mut kept_place = use_hook(|| CopyValue::new(None::<(Location, ScrollAnchor)>));
    use_effect(move || {
        let location = location();
        let turn = turns.begin();
        let mut html = html;
        let mut loaded = loaded;
        // Reading reload_trigger subscribes this effect to it, so a manual
        // reload or a file-watcher event re-runs the load as well.
        let _ = state.reload_trigger.read();

        // A preview belongs to the document it was shown over; the page
        // puts it away itself once the next render settles, but that can
        // be a while after the document has gone.
        let _ = document::eval("window.Arto?.linkPreview?.hide?.();");

        if let Some((_, place)) = kept_place.take().filter(|(at, _)| *at == location) {
            state.pending_scroll_anchor.set(Some(place));
        }
        let place = *state.pending_scroll_anchor.peek();

        // Handle scroll position SYNCHRONOUSLY before spawning async task.
        // This ensures the onRenderComplete callback is registered before
        // MutationObserver triggers #executeBatchRender().
        handle_scroll_anchor(&mut state);

        read_as.set(crate::sources::revision(&location));
        spawn(async move {
            tracing::info!(%location, "Loading and rendering a document");

            let read = crate::sources::read(&location).await;
            // A read that took long may finish after the reader has moved
            // on, or after a newer read of the same document; its answer is
            // no longer the page's.
            if !turn.is_latest() {
                tracing::debug!(%location, "Dropping a read the reader has moved past");
                return;
            }
            match read {
                Ok(Text {
                    text: content,
                    markdown,
                }) => {
                    // Before the text, which is drawn into a page out of sight
                    // until then.
                    if state.document.peek().content != DocumentContent::File(location.clone()) {
                        let read = location.clone();
                        state.update_document(move |document| {
                            document.content = DocumentContent::File(read);
                        });
                    }
                    let rendered = markdown.then(|| render_to_html_with_toc(&content, &location));
                    match rendered {
                        Some(Ok(rendered)) => {
                            html.set(rendered.html);
                            loaded.set(Some(location.clone()));
                            state.headings.set(rendered.headings);
                            state.reading_profile.set(Some(Arc::new(rendered.reading)));
                            let source = RenderedSource::new(location.clone(), content);
                            let generation = source.generation;
                            let text = source.source.clone();
                            state.rendered_source.set(Some(source));
                            tracing::trace!(%location, "Rendered as Markdown");
                            show_changes(state, location.clone(), text, generation).await;
                        }
                        // Not Markdown, or Markdown that did not render: shown
                        // as the plain text it is.
                        failed => {
                            if let Some(Err(error)) = failed {
                                tracing::warn!(
                                    %location,
                                    %error,
                                    "Markdown parsing failed, rendering as plain text"
                                );
                            } else {
                                tracing::info!(%location, "Rendering non-markdown file as plain text");
                            }
                            let escaped_content = html_escape::encode_text(&content);
                            let plain_html = format!(
                                r#"<pre class="plain-text-viewer">{}</pre>"#,
                                escaped_content
                            );
                            html.set(plain_html);
                            loaded.set(Some(location.clone()));
                            state.headings.set(Vec::new());
                            state.rendered_source.set(None);
                            state.reading_profile.set(None);
                            forget_changes(state);
                        }
                    }

                    // The reader's highlights go on first: the search marks
                    // are drawn around them. Only a rendered document has
                    // any; plain text is one code block, which is not marked.
                    let generation = state
                        .rendered_source
                        .peek()
                        .as_ref()
                        .map(|rendered| rendered.generation);
                    let highlights = take_up(state, generation.and(Some(&location)));
                    let show = show_js(&location, &highlights, generation);

                    // Re-apply search highlighting after content changes
                    // This preserves search state across document changes
                    reapply_search(&show).await;
                }
                Err(reason) => {
                    // Report the failure as the document's content
                    kept_place.set(place.map(|place| (location.clone(), place)));
                    let failed = DocumentContent::FileError(location, reason);
                    if state.document.peek().content != failed {
                        state.update_document(move |document| document.content = failed);
                    }
                    state.rendered_source.set(None);
                    state.reading_profile.set(None);
                    forget_changes(state);
                    // Nor has it highlights, which the contents would go on listing.
                    take_up(state, None);
                    loaded.set(None);
                    html.set(String::new());
                }
            }
        });
    });
}

/// Mark the changes again when the configuration changes, so that turning
/// them off or on, or ignoring spacing, answers on the page already open
/// rather than on the next document.
fn use_changes_on_config(state: AppState) {
    use_effect(move || {
        let _ = state.config_revision.read();
        let Some(rendered) = state.rendered_source.peek().clone() else {
            return;
        };
        spawn(async move {
            show_changes(
                state,
                rendered.location,
                rendered.source,
                rendered.generation,
            )
            .await;
        });
    });
}

/// Mark on the page what changed in `document` since it was last read, for the
/// render `generation` drawn from `source`.
///
/// Reading the version last read and comparing it is file work and a diff,
/// so it runs off the UI thread; by the time it is done the reader may have
/// moved on, and a result for a render no longer on screen is dropped.
async fn show_changes(mut state: AppState, document: Location, source: Arc<str>, generation: u64) {
    let reading = CONFIG.read().reading.clone();
    let comparison = if reading.show_changes {
        tokio::task::spawn_blocking(move || {
            // Turned off while this waited for a thread: keep nothing.
            if !CONFIG.read().reading.show_changes {
                return crate::baselines::Comparison::default();
            }
            crate::baselines::compare(&document, &source, reading.ignore_whitespace_changes)
        })
        .await
        .unwrap_or_default()
    } else {
        crate::baselines::Comparison::default()
    };
    let current = state
        .rendered_source
        .peek()
        .as_ref()
        .map(|rendered| rendered.generation);
    // Another document, or the configuration changed again: a later call
    // answers for what is on screen now.
    if current != Some(generation) || CONFIG.read().reading != reading {
        return;
    }
    let read_at = comparison.read_at.map(|read_at| read_at.timestamp_millis());
    let js = set_changes_js(&comparison.changes, generation, read_at);
    state.changes.set(comparison.changes);
    let _ = document::eval(&js);
}

/// Take the marks of what changed off the page, now showing something that is
/// not a Markdown render: the layer they are drawn in outlives the page's own
/// elements, and nothing else would clear it.
fn forget_changes(mut state: AppState) {
    state.changes.set(Vec::new());
    let _ = document::eval("window.Arto?.changes?.clear?.()");
}

/// Hand `changes` to the page for the render `generation`, with when the
/// version they are measured from was read (ms since the epoch) for the page
/// to say since when.
///
/// The renderer module is imported asynchronously, and the first document a
/// window opens can arrive before it has installed `window.Arto`; the call
/// waits for it rather than being lost.
fn set_changes_js(changes: &[Change], generation: u64, read_at: Option<i64>) -> String {
    let changes = serde_json::to_string(changes).unwrap_or_else(|_| "[]".to_string());
    let read_at = read_at.map_or_else(|| "null".to_string(), |ms| ms.to_string());
    format!(
        r#"(async () => {{
            for (let i = 0; i < 500 && !window.Arto?.changes; i++) {{
                await new Promise((resolve) => setTimeout(resolve, 10));
            }}
            window.Arto?.changes?.set({changes}, {generation}, {read_at});
        }})();"#
    )
}

/// Handle scroll position when navigating to a file.
///
/// If pending_scroll_anchor is set (from back/forward navigation or a reload),
/// restore that position in two phases:
/// 1. Immediately when DOM content changes (MutationObserver, before browser paint)
/// 2. After Mermaid/KaTeX rendering completes (adjusts for content height changes)
///
/// The value is an anchor rather than a pixel offset — a source line plus a
/// fraction of the block on that line, see `frontend/src/scroll-anchor.ts` —
/// so the two phases can disagree about how tall the document is and still
/// land on the same content.
///
/// A pending fragment (from a `file.md#heading` link) wins over both: the
/// heading is scrolled into view once the document is in the DOM, and again
/// after Mermaid/KaTeX rendering has settled the layout.
///
/// Otherwise, reset to top immediately (for new navigation like clicking a link).
fn handle_scroll_anchor(state: &mut AppState) {
    let pending_scroll = state.pending_scroll_anchor.take();
    let pending_fragment = state.pending_scroll_fragment.take();

    if let Some(fragment) = pending_fragment {
        let jump = scroll_to_heading_js(&fragment);
        let fragment_js = format!(
            r#"(() => {{
                const jump = () => {{ {jump} }};
                const container = document.querySelector('.markdown-body');
                let observer;
                if (container) {{
                    observer = new MutationObserver(() => {{
                        if (observer) {{
                            observer.disconnect();
                            observer = null;
                        }}
                        jump();
                    }});
                    observer.observe(container, {{ childList: true }});
                    setTimeout(() => {{
                        if (observer) {{
                            observer.disconnect();
                            observer = null;
                        }}
                    }}, 5000);
                }}
                window.Arto.render.onComplete(() => {{
                    if (observer) {{
                        observer.disconnect();
                        observer = null;
                    }}
                    jump();
                }});
            }})();"#
        );
        let _ = document::eval(&fragment_js);
        tracing::debug!(fragment, "Scheduled scroll to heading after render");
        return;
    }

    if let Some(scroll) = pending_scroll {
        // Fast path: scrolling to top doesn't need two-phase restoration
        if scroll.is_top() {
            let _ = document::eval(SCROLL_RESET_JS);
            tracing::debug!("Reset scroll position to top (fast path)");
            return;
        }

        // Two-phase scroll restoration for non-zero positions:
        // Phase 1: MutationObserver on .markdown-body fires synchronously after innerHTML
        //          update but before browser paint, preventing visible scroll flash.
        // Phase 2: onRenderComplete fires after Mermaid/KaTeX render, adjusting for any
        //          content height changes from dynamic rendering.
        let scroll_js = format!(
            r#"(() => {{
                const target = {};
                const container = document.querySelector('.markdown-body');
                let observer;
                if (container) {{
                    observer = new MutationObserver(() => {{
                        if (observer) {{
                            observer.disconnect();
                            observer = null;
                        }}
                        window.Arto.scroll.toAnchor(target);
                    }});
                    observer.observe(container, {{ childList: true }});
                    // Fallback: ensure the observer is disconnected even if no mutation occurs.
                    setTimeout(() => {{
                        if (observer) {{
                            observer.disconnect();
                            observer = null;
                        }}
                    }}, 5000);
                }}
                window.Arto.render.onComplete(() => {{
                    if (observer) {{
                        observer.disconnect();
                        observer = null;
                    }}
                    window.Arto.scroll.toAnchor(target);
                }});
            }})();"#,
            serde_json::to_string(&scroll).unwrap_or_else(|_| "null".to_string())
        );
        let _ = document::eval(&scroll_js);
        tracing::debug!(?scroll, "Scheduled two-phase scroll position restoration");
    } else {
        // Reset to top immediately for new navigation
        let _ = document::eval(SCROLL_RESET_JS);
        tracing::debug!("Reset scroll position to top");
    }
}

/// Re-apply search highlighting after DOM changes, after running `before`
/// (the script that draws the reader's highlights).
/// This is called after content rendering to preserve search state across
/// document changes.
async fn reapply_search(before: &str) {
    // Use MutationObserver to detect when DOM is actually updated, then reapply.
    // This is more robust than RAF-based timing which is not guaranteed.
    //
    // Flow:
    // 1. html.set() marks signal dirty (Rust side)
    // 2. This function runs and sets up MutationObserver
    // 3. Dioxus updates DOM (innerHTML changes)
    // 4. MutationObserver fires → reapply() is called
    // 5. Fallback timeout ensures reapply even if no mutation detected
    let script = indoc::indoc! {r#"
        (() => {
            let called = false;
            const doReapply = () => {
                if (called) return;
                called = true;
                __DRAW_HIGHLIGHTS__
                window.Arto.search.reapply();
            };

            const container = document.querySelector('.markdown-body');
            if (!container) {
                // Container doesn't exist yet - Dioxus may still be building the DOM.
                // Wait for it to appear using MutationObserver on document.body.
                const bodyObserver = new MutationObserver(() => {
                    if (document.querySelector('.markdown-body')) {
                        bodyObserver.disconnect();
                        // Container appeared, wait one frame for content to render
                        requestAnimationFrame(doReapply);
                    }
                });
                bodyObserver.observe(document.body, { childList: true, subtree: true });

                // Fallback timeout in case container never appears
                setTimeout(() => {
                    bodyObserver.disconnect();
                    doReapply();
                }, 100);
                return;
            }

            const observer = new MutationObserver(() => {
                observer.disconnect();
                // Wait one frame after mutation to ensure rendering is complete
                requestAnimationFrame(doReapply);
            });

            // Note: childList + subtree is sufficient for innerHTML changes.
            // characterData is not needed since innerHTML replacement triggers childList mutations.
            observer.observe(container, {
                childList: true,
                subtree: true
            });

            // Fallback: if no mutation within 100ms, reapply anyway
            // This handles edge cases like navigating to the same file
            setTimeout(() => {
                observer.disconnect();
                doReapply();
            }, 100);
        })();
    "#}
    .replace("__DRAW_HIGHLIGHTS__", before);
    let _ = document::eval(&script).await;
}

/// Hook to read the document again when it changes, or when it may be back
/// after it could not be read.
fn use_file_watcher(
    location: ReadSignal<Location>,
    unreadable: ReadSignal<Option<Unreadable>>,
    read_as: CopyValue<Option<Revision>>,
    mut state: AppState,
) {
    let watched = use_memo(move || (location(), unreadable.read().is_some()));
    use_watch(
        watched.into(),
        move |(location, lost): (Location, bool)| {
            let watch = if lost {
                crate::sources::watch_for_return(&location)
            } else {
                crate::sources::watch_document(&location)
            };
            // What happened to the file between the read and the watch is
            // told by nothing else. A source of its own tells for itself.
            if crate::sources::local_path(&location).is_some() {
                let mut state = state;
                spawn(async move {
                    FILE_WATCHER.settled().await;
                    if state.current_location().as_ref() == Some(&location)
                        && crate::sources::revision(&location) != *read_as.read()
                    {
                        state.reload_document();
                    }
                });
            }
            watch
        },
        move |()| {
            tracing::info!(location = ?*location.peek(), "File change detected, reloading");
            state.reload_document();
        },
    );
}

/// Hook to setup JavaScript handler for markdown link clicks
fn use_link_click_handler(location: ReadSignal<Location>, state: AppState) {
    use_effect(move || {
        let location = location();
        let mut eval_provider = document::eval(indoc::indoc! {r#"
            window.handleMarkdownLinkClick = (path, button) => {
                // Where to come back to, named by content rather than by
                // pixels; see `frontend/src/scroll-anchor.ts`.
                //
                // The document is clickable before the renderer module, which
                // is imported asynchronously, has installed `window.Arto`.
                // Asking it unguarded would throw inside the inline handler
                // that already called preventDefault, so the click would do
                // nothing at all; the top of the document is the right answer
                // that early anyway.
                const anchor = window.Arto?.scroll?.anchor?.() ?? { line: 0, fraction: 0 };
                dioxus.send({ path, button, scroll_anchor: anchor });
            };
        "#});

        let state_clone = state;

        spawn(async move {
            while let Ok(click_data) = eval_provider.recv::<LinkClickData>().await {
                handle_link_click(click_data, &location, &state_clone);
            }
        });
    });
}

/// Hook to answer the page's requests for a linked document's preview.
///
/// The page registers the request callback once `window.Arto` exists, which
/// may be after this effect runs, hence the wait. Each answer goes back as
/// `resolve(seq, html | null)`.
fn use_link_preview_handler(location: ReadSignal<Location>) {
    use_effect(move || {
        let location = location();
        let mut eval_provider = document::eval(&once_arto_has(
            "linkPreview.onRequest",
            "window.Arto.linkPreview.onRequest((request) => dioxus.send(request));",
        ));

        spawn(async move {
            while let Ok(LinkPreviewRequest { seq, link }) =
                eval_provider.recv::<LinkPreviewRequest>().await
            {
                // Each on its own, so a large document being rendered does
                // not hold up the answer for the link the pointer moved to.
                let location = location.clone();
                spawn(async move {
                    let html = match crate::link_preview::preview(location, link.clone()).await {
                        Ok(html) => Some(html),
                        Err(reason) => {
                            tracing::debug!(%link, %reason, "No preview for link");
                            None
                        }
                    };
                    let html_json = serde_json::to_string(&html.as_deref())
                        .unwrap_or_else(|_| "null".to_string());
                    let _ = document::eval(&format!(
                        "window.Arto?.linkPreview?.resolve?.({seq}, {html_json});"
                    ));
                });
            }
        });
    });
}

/// Handle a markdown link click event
fn handle_link_click(click_data: LinkClickData, current: &Location, state: &AppState) {
    let LinkClickData {
        path,
        button,
        scroll_anchor,
    } = click_data;

    tracing::info!("Markdown link clicked: {} (button: {})", path, button);

    let how = match button {
        MIDDLE_CLICK => LinkOpen::NewWindow,
        LEFT_CLICK => LinkOpen::Here { scroll_anchor },
        _ => {
            tracing::debug!("Ignoring click with button: {}", button);
            return;
        }
    };
    open_document_link(state, current, &path, how);
}

/// Hook to register Rust clipboard handlers accessible from JavaScript.
///
/// Registers `window.rustCopyText(text)` and `window.rustCopyImage(dataUrl)` functions
/// that bridge JS clipboard requests to Rust's native clipboard utilities.
fn use_clipboard_handlers() {
    use_effect(|| {
        // Text copy handler
        spawn(async {
            let mut eval = document::eval(indoc::indoc! {r#"
                window.rustCopyText = (text) => {
                    dioxus.send({ type: "text", data: text });
                };
            "#});

            while let Ok(msg) = eval.recv::<serde_json::Value>().await {
                if let Some(text) = msg.get("data").and_then(|v| v.as_str()) {
                    let text = text.to_string();
                    std::thread::spawn(move || {
                        crate::utils::clipboard::copy_text(&text);
                    });
                }
            }
        });

        // Image copy handler
        spawn(async {
            let mut eval = document::eval(indoc::indoc! {r#"
                window.rustCopyImage = (dataUrl) => {
                    dioxus.send({ type: "image", data: dataUrl });
                };
            "#});

            while let Ok(msg) = eval.recv::<serde_json::Value>().await {
                if let Some(data_url) = msg.get("data").and_then(|v| v.as_str()) {
                    let data_url = data_url.to_string();
                    std::thread::spawn(move || {
                        crate::utils::clipboard::copy_image_from_data_url(&data_url);
                    });
                }
            }
        });
    });
}

/// Hook to setup context menu handler for right-clicks on content
///
/// Uses global state to avoid re-rendering FileViewer when menu state changes.
/// This preserves text selection in the content.
fn use_context_menu_handler(location: ReadSignal<Location>) {
    use_effect(move || {
        // The menu's path actions are a file's.
        let file = crate::sources::local_path(&location()).map(Path::to_path_buf);
        let base_dir = file.as_deref().map(base_dir_of).unwrap_or_default();

        // Setup JS context menu handler using the exported function
        let mut eval_provider = document::eval(&once_arto_has(
            "contextMenu.setup",
            "window.Arto.contextMenu.setup((data) => dioxus.send(data));",
        ));

        spawn(async move {
            while let Ok(data) = eval_provider.recv::<ContextMenuData>().await {
                tracing::debug!(?data, "Context menu triggered");
                // Write to global state (doesn't subscribe FileViewer)
                open_context_menu(ContentContextMenuState {
                    data,
                    current_file: file.clone(),
                    base_dir: base_dir.clone(),
                });
            }
        });
    });
}

/// The loads of the page in the order they began, so that only the latest
/// may put what it read on the page.
#[derive(Clone, Default)]
struct LoadTurns(std::rc::Rc<std::cell::Cell<u64>>);

impl LoadTurns {
    fn begin(&self) -> LoadTurn {
        let number = self.0.get() + 1;
        self.0.set(number);
        LoadTurn {
            turns: self.clone(),
            number,
        }
    }
}

struct LoadTurn {
    turns: LoadTurns,
    number: u64,
}

impl LoadTurn {
    fn is_latest(&self) -> bool {
        self.turns.0.get() == self.number
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_load_begun_last_may_fill_the_page() {
        let turns = LoadTurns::default();

        let first = turns.begin();
        let second = turns.begin();

        assert!(!first.is_latest());
        assert!(second.is_latest());
    }
}
