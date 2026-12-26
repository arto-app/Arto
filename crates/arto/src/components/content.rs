mod context_menu;
mod context_menu_state;
mod file_error_view;
mod file_viewer;
mod gutter;
mod preferences_view;
mod search_handler;
mod trace;
mod welcome_view;

use dioxus::prelude::*;
use rust_i18n::t;

use crate::scroll_anchor::ScrollAnchor;
use crate::state::{AppState, DocumentContent};
use file_error_view::FileErrorView;
use file_viewer::FileViewer;
use gutter::ContentsGutter;
use welcome_view::WelcomeView;

// Re-export for menu system
pub use preferences_view::{set_preferences_tab_to_about, PreferencesView};

// Re-export context menu types for App-level rendering
pub use context_menu::ContentContextMenu;
pub use context_menu_state::{close_context_menu, CONTENT_CONTEXT_MENU};

// Re-export search handler for App-level setup
pub use search_handler::use_search_handler;

#[component]
pub fn Content() -> Element {
    let state = use_context::<AppState>();
    let zoom_level = state.zoom_level;

    // Memoize the document's content so unrelated writes to the state do not
    // re-render Content and its children, which would disturb the scroll
    // position.
    let content = use_memo(move || state.document.read().content.clone());

    // Here rather than in the file viewer, which is gone by the time the
    // reader has left for a page with no Markdown on it.
    use_effect(move || crate::lenses::follow_rerender(state));

    // Use CSS zoom property for vector-based scaling (not transform: scale)
    // This ensures fonts and images remain sharp at any zoom level.
    // Applied to a wrapper INSIDE the scroll container (.content) rather than
    // on .content itself, because zoom on a scroll container causes WebKit to
    // miscalculate scrollHeight, producing extra blank space at the bottom.
    let zoom_style = format!("zoom: {};", zoom_level());

    // Set up scroll position tracking via JavaScript
    use_scroll_anchor_tracker(state);
    use_measure_on_zoom(zoom_level);

    let headings = state.headings;

    // The trace answers to the setting first and to the width last; the
    // gutter only to the width. Both come from `AppState`, so narrowing the
    // window folds them and widening brings them back as configured.
    let trace_visible = use_memo(move || state.trace_visible());
    let gutter_visible = use_memo(move || state.visible_chrome().gutter);
    let trace_count = use_memo(move || state.trace_count());

    // With nothing to read, the whole area is the welcome page — the trace and the
    // gutter have nothing to say beside it.
    let showing_welcome = use_memo(move || state.document.read().is_empty());

    rsx! {
        div {
            class: "content-area",

        // The documents read before this one, at the edge of the page. Always
        // mounted, so that it can be *seen* to arrive and leave: a column that
        // is only rendered while it applies has no way to fade.
        trace::MarginTrace {
            count: trace_count(),
            visible: trace_visible() && !showing_welcome(),
        }

        div {
            class: "content",

            // Apply zoom wrapper to all content (user content gets zoomed, system UI doesn't need it but wrapper is harmless)
            div {
                style: "{zoom_style}",

                match content() {
                    DocumentContent::File(location) => {
                        rsx! { FileViewer { location } }
                    },
                    DocumentContent::FileError(location, error) => {
                        let filename = crate::sources::name(&location)
                            .unwrap_or_else(|| t!("content.unknown_file").to_string());
                        let path = location.to_string();
                        rsx! { FileErrorView { filename, path, reason: error } }
                    },
                    // A window with nothing open shows what there is to
                    // read rather than explaining that nothing is open.
                    _ => rsx! { WelcomeView {} },
                }
            }
        }

        // The scrollbar as the reader sees it, over the native one that
        // catches the clicks. See `frontend/src/scroll-indicator.ts`.
        div {
            class: "scroll-indicator",
            "aria-hidden": "true",
            div { class: "scroll-indicator-thumb" }
        }

        // The contents live beside the document rather than in a panel of
        // their own: always there, in the page's own right margin, and
        // impossible to open by accident because there is nothing to open.
        //
        // Held open by name, the same list stays out without the ruler — which
        // is what makes `contents.toggle` reach the headings at a width that
        // folded the ruler away.
        if !showing_welcome() && (gutter_visible() || *state.contents_open.read()) {
            ContentsGutter { headings: headings(), ruler: gutter_visible() }
        }
        }
    }
}

/// Ask the chrome set beside the page to measure itself again after a zoom.
///
/// The margin trace stands in the page's own margin, and that margin is what
/// zoom takes: the column is magnified, the trace is not. Nothing in the page
/// announces it — the window has not been resized, and the page's layout size
/// is unchanged, only the scale it is drawn at — so the measurement is asked
/// for from here, where the zoom is known. See `frontend/src/reading-position.ts`.
///
/// Whether a table is taller than the view is decided on how tall it is drawn,
/// so zoom changes that answer too; see `frontend/src/sticky-table-head.ts`.
///
/// So does whether the end of the page is in view, which the scroll listener
/// reports: a magnified page is taller without anything having resized.
fn use_measure_on_zoom(zoom_level: Signal<f64>) {
    use_effect(move || {
        let _ = zoom_level();
        document::eval(
            "window.Arto?.readingPosition?.refresh?.();\
             window.Arto?.stickyTableHead?.refresh?.();\
             window.__artoScrollHandler?.();",
        );
    });
}

/// Hook to track scroll position via JavaScript and update state.
/// Uses a passive scroll listener that sends position updates to Rust.
fn use_scroll_anchor_tracker(mut state: AppState) {
    use_effect(move || {
        let mut eval = document::eval(indoc::indoc! {r#"
            // Set up scroll listener on .content element
            const content = document.querySelector('.content');
            if (content) {
                // Remove any existing listener to prevent duplicates
                if (window.__artoScrollHandler) {
                    content.removeEventListener('scroll', window.__artoScrollHandler);
                }

                // What travels is an anchor, not a pixel offset: the line at
                // the top of the view plus how far into that block it sits.
                // The document changes height after it appears — diagrams and
                // formulas are drawn as the reader reaches them — so a pixel
                // offset stops meaning the same place. See
                // `frontend/src/scroll-anchor.ts`.
                //
                // Coalesced to one frame: naming the anchor measures blocks,
                // and a scroll event arrives more often than the frames those
                // measurements are worth. The trailing frame still fires, so
                // where the reader stopped is always the last value sent.
                //
                // The listener outlives the wait for the renderer module,
                // which is imported asynchronously and installs `window.Arto`
                // only once it resolves. Until then there is no anchor to
                // name, and asking for one unguarded would throw on every
                // frame the reader scrolls before the app has finished
                // starting.
                //
                // The anchor stops advancing once the last screen is
                // reached, so whether the bottom is in view travels beside
                // it. A document that has not been scrolled is at its top
                // even when it fits on one screen.
                const sendAnchor = () => {
                    // Paper has no place to be reading at, and the app drawing
                    // itself anew for one would blank the print: see
                    // `frontend/src/print-hold.ts`. The page changes size
                    // again after it, which reports the real one.
                    if (window.matchMedia('print').matches) {
                        return;
                    }
                    const anchor = window.Arto?.scroll?.anchor?.();
                    if (anchor) {
                        const atEnd = content.scrollTop > 0
                            && content.scrollTop + content.clientHeight >= content.scrollHeight - 2;
                        dioxus.send({ ...anchor, atEnd });
                    }
                };

                let pendingAnchor = false;
                window.__artoScrollHandler = () => {
                    if (pendingAnchor) {
                        return;
                    }
                    pendingAnchor = true;
                    requestAnimationFrame(() => {
                        pendingAnchor = false;
                        sendAnchor();
                    });
                };

                content.addEventListener('scroll', window.__artoScrollHandler, { passive: true });

                // The end can come into view or leave it without a scroll:
                // a diagram drawn late makes the page taller, and a wider
                // window makes it shorter. Report again when either size
                // changes.
                window.__artoScrollResize?.disconnect();
                window.__artoScrollResize = new ResizeObserver(window.__artoScrollHandler);
                window.__artoScrollResize.observe(content);
                if (content.firstElementChild) {
                    window.__artoScrollResize.observe(content.firstElementChild);
                }

                // Send initial position
                sendAnchor();
            }
        "#});

        spawn(async move {
            while let Ok(report) = eval.recv::<ScrollReport>().await {
                state.current_scroll_anchor.set(report.anchor);
                if *state.scrolled_to_end.peek() != report.at_end {
                    state.scrolled_to_end.set(report.at_end);
                }
            }
        });
    });
}

/// What the scroll listener reports: where the reader is, and whether the
/// bottom of the document is in view.
///
/// Kept apart from [`ScrollAnchor`], which is stored in the history and
/// restored from it; being at the end is a fact about this moment, not a
/// place to return to.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScrollReport {
    #[serde(flatten)]
    anchor: ScrollAnchor,
    #[serde(default)]
    at_end: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_carries_the_anchor_and_the_end() {
        let report: ScrollReport =
            serde_json::from_str(r#"{"line":42,"fraction":0.5,"atEnd":true}"#).unwrap();
        assert_eq!(
            report,
            ScrollReport {
                anchor: ScrollAnchor {
                    line: 42,
                    fraction: 0.5
                },
                at_end: true,
            }
        );
    }

    #[test]
    fn a_report_without_the_end_is_not_at_the_end() {
        let report: ScrollReport = serde_json::from_str(r#"{"line":0,"fraction":0}"#).unwrap();
        assert_eq!(report.anchor, ScrollAnchor::TOP);
        assert!(!report.at_end);
    }
}
