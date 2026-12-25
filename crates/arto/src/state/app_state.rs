use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

use crate::components::sidebar::context_menu::SidebarContextMenuData;
use crate::config::{normalize_content_zoom, DEFAULT_ZOOM_LEVEL, ZOOM_STEP};
use crate::highlights::card::OpenCard;
use crate::highlights::{Highlight, HighlightId, HighlightPlace};
use crate::markdown::{HeadingInfo, ReadingProfile};
use crate::pinned_search::PinnedSearchId;
use crate::scroll_anchor::ScrollAnchor;
use crate::theme::Theme;

mod document;
mod focus_mode;
mod focused_panel;
mod layout;
mod sidebar;
pub(crate) mod sidebar_cursor;

pub use document::{Document, DocumentContent, Unreadable};
pub use focused_panel::*;
pub use sidebar::{Face, Group, PanelRow, Sidebar, TreeRow};

/// Information about a single search match.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchMatch {
    /// 0-based index of this match
    pub index: usize,
    /// The matched text itself
    pub text: String,
    /// Surrounding context including the match
    pub context: String,
    /// Start position of match within context (byte index)
    pub context_start: usize,
    /// End position of match within context (byte index)
    pub context_end: usize,
}

/// Per-window application state.
///
/// # Copy Semantics
///
/// This struct implements `Copy` because all fields are `Signal<T>`, which are cheap to copy
/// (they contain only Arc pointers internally). This allows passing `AppState` to closures
/// and async blocks without explicit `.clone()` calls, making the code cleaner.
///
/// **This aligns with Dioxus design philosophy**: `Signal<T>` is intentionally `Copy` to enable
/// ergonomic state passing in reactive UIs. Wrapping `Signal` fields in a `Copy` struct is the
/// recommended pattern in Dioxus applications.
///
/// # Why Per-field Signals?
///
/// We use per-field `Signal<T>` instead of `Signal<AppState>` for fine-grained reactivity:
/// - Changing `current_theme` doesn't trigger re-renders in components that only watch `document`
/// - Different components can update different fields concurrently without conflicts
/// - Components subscribe only to the fields they need (e.g., Header watches theme, Content watches the document)
///
/// If we used `Signal<AppState>`, any field change would trigger re-renders in ALL components
/// that access the state, causing unnecessary performance overhead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppState {
    /// The one document this window is reading.
    pub document: Signal<Document>,
    /// Bumped on every change to `document`, so work begun for one document
    /// can tell, when it finishes, whether the window has moved on since.
    pub document_revision: Signal<u64>,
    pub current_theme: Signal<Theme>,
    pub zoom_level: Signal<f64>,
    /// Whether the content area ignores the markdown body's max-width and fills the pane.
    pub content_full_width: Signal<bool>,
    /// Whether the window keeps the document and puts the rest away. See
    /// `focus_mode.rs`. Per window and never persisted, like the palette.
    pub focus_mode: Signal<bool>,
    /// The document focus mode was entered on; going to another ends it.
    pub focus_document: Signal<Option<arto_types::Location>>,
    pub sidebar: Signal<Sidebar>,
    /// Headings of the document being read, drawn as the contents gutter
    /// beside it.
    pub headings: Signal<Vec<HeadingInfo>>,
    pub position: Signal<LogicalPosition<i32>>,
    pub size: Signal<LogicalSize<u32>>,
    /// Bumped whenever `config.json` changes.
    ///
    /// The configuration lives behind a plain lock rather than a signal, so
    /// nothing subscribes to it. Anything derived from it reads this instead,
    /// which is what makes a saved preference redraw the window that is
    /// looking at it.
    pub config_revision: Signal<u32>,
    /// Whether the contents are held open.
    ///
    /// Resting in the gutter brings the same list out under the pointer; this
    /// is the list asked for by name, which stays out until it is dismissed
    /// and answers to the keyboard while it does. It is also the only way to
    /// the headings at a width that folded the gutter away.
    pub contents_open: Signal<bool>,
    /// Which heading the keys are on while the contents are held open, as an
    /// index into [`Self::headings`].
    pub contents_cursor: Signal<Option<usize>>,
    /// What is typed into the palette, and which row the keys act on.
    ///
    /// Here rather than inside the palette, because the keys that move through
    /// it are bindings like any other: they are dispatched from outside the
    /// component, so what they move has to be reachable from there. Reset when
    /// the palette opens.
    pub palette_query: Signal<String>,
    pub palette_cursor: Signal<Option<usize>>,
    /// How many rows the palette is showing, written by the palette each time
    /// it draws. The keys need it to know where the list ends.
    pub palette_rows: Signal<usize>,
    /// Whether the palette is showing.
    ///
    /// It is the quickest window on the history — open, return, back to the
    /// last document — so it is per-window state and never persisted.
    pub palette_open: Signal<bool>,
    // Search state (not persisted, managed via JavaScript for IME compatibility)
    pub search_open: Signal<bool>,
    pub search_match_count: Signal<usize>,
    pub search_current_index: Signal<usize>,
    /// Initial search text to populate when the find field opens
    pub search_initial_text: Signal<Option<String>>,
    /// Monotonic counter bumped on every open-search request, so the search
    /// input is (re)focused even when the bar is already open.
    pub search_focus_request: Signal<u64>,
    /// Current search query string
    pub search_query: Signal<Option<String>>,
    /// All search matches with context
    pub search_matches: Signal<Vec<SearchMatch>>,
    /// Pinned search matches by ID
    pub pinned_matches: Signal<HashMap<PinnedSearchId, Vec<SearchMatch>>>,
    /// The reader's highlights on the document shown, as kept.
    pub highlights: Signal<Vec<Highlight>>,
    /// Where the page found each of [`Self::highlights`], as it last said.
    /// A highlight it has not reported on yet has no entry.
    pub highlight_places: Signal<HashMap<HighlightId, HighlightPlace>>,
    /// The highlight whose card is open over the page, if any.
    pub highlight_card: Signal<Option<OpenCard>>,
    /// How many times a card was asked for: the page answers where a
    /// highlight is some time later, and an answer to an earlier ask must not
    /// replace the card asked for since.
    pub highlight_card_asks: Signal<u64>,
    /// Pending scroll position to restore after navigation (for back/forward).
    /// When Some, FileViewer will scroll to this position instead of resetting to top.
    pub pending_scroll_anchor: Signal<Option<ScrollAnchor>>,
    /// Heading id to scroll to once the next document has rendered, from a
    /// link such as `other.md#section`. Takes precedence over
    /// `pending_scroll_anchor`.
    pub pending_scroll_fragment: Signal<Option<String>>,
    /// Current scroll position of the content area.
    /// Updated by scroll events, used to save position before back/forward navigation.
    pub current_scroll_anchor: Signal<ScrollAnchor>,
    /// Whether the bottom of the document is in view, which the anchor
    /// cannot say: the block at the top of the view stops advancing once the
    /// last screen is reached.
    pub scrolled_to_end: Signal<bool>,
    /// Reload trigger counter. Incrementing this forces FileViewer to re-read the file
    /// from disk without going through the use_memo PartialEq gate in content.rs.
    /// Used by manual reload (header button, context menu) and file watcher.
    pub reload_trigger: Signal<usize>,
    /// Which panel currently has keyboard focus (for context-aware keybindings).
    pub focused_panel: Signal<FocusedPanel>,
    /// Where the keyboard is in the panel: the row it is on, in whichever
    /// face is showing.
    ///
    /// A row rather than a position, because the faces are all lists of the
    /// same thing — a document, or a folder — and a row survives the
    /// list being rebuilt under it, which a position does not. See
    /// [`PanelRow`] for why it is not simply a path.
    pub panel_cursor: Signal<Option<PanelRow>>,
    /// Whether the left sidebar overlay is currently shown (hover/focus triggered).
    /// Transient UI state — not persisted.
    pub left_hover_active: Signal<bool>,
    /// Left-sidebar file-tree context menu state (position, target, window list).
    ///
    /// Held here — not in a tree node — so watcher-driven remounts of the file
    /// tree cannot unmount an open menu. Rendered once at the app-container root
    /// by `SidebarContextMenuHost`. Transient UI state — not persisted.
    pub sidebar_context_menu: Signal<Option<SidebarContextMenuData>>,
    /// Monotonic counter that remounts the file tree on file-system changes or
    /// manual reload. Lives in `AppState` (rather than a local `FileExplorer`
    /// signal) so the hoisted context menu's "Reload" action can trigger a
    /// refresh from outside the tree subtree. Transient UI state — not persisted.
    pub sidebar_refresh_counter: Signal<u32>,
    /// Bumped when this window records a visit.
    ///
    /// The history itself lives outside Dioxus (`crate::visits::VISITS`) and
    /// announces itself over a broadcast, which every window hears — including
    /// this one, one poll of the runtime later. The lists in *this* window
    /// read this signal instead, so what the window did shows in the same
    /// frame as the document it did it to.
    pub visits_revision: Signal<u32>,
    /// The source the document on screen was rendered from, which lenses
    /// read out of. `None` while nothing Markdown is shown.
    pub rendered_source: Signal<Option<crate::lenses::RenderedSource>>,
    /// What the document on screen asks a reader to read, block by block.
    /// Set and cleared with `rendered_source`.
    pub reading_profile: Signal<Option<Arc<ReadingProfile>>>,
    /// What changed in the document on screen since it was last read.
    pub changes: Signal<Vec<crate::baselines::Change>>,
    /// The page lenses open in this window: the one applied takes the
    /// document's places, the others wait to be switched to.
    pub page_lenses: Signal<Vec<crate::lenses::LensRun>>,
    /// The lenses that mark blocks or open a popover, open over the page in
    /// the order they were opened.
    pub overlay_lenses: Signal<Vec<crate::lenses::LensRun>>,
}

impl AppState {
    /// Create a new AppState with the specified theme.
    /// Used when creating windows with specific initial state.
    pub fn new(theme: Theme) -> Self {
        Self {
            document: Signal::new(Document::default()),
            document_revision: Signal::new(0),
            current_theme: Signal::new(theme),
            zoom_level: Signal::new(DEFAULT_ZOOM_LEVEL),
            content_full_width: Signal::new(false),
            focus_mode: Signal::new(false),
            focus_document: Signal::new(None),
            sidebar: Signal::new(Sidebar::default()),
            headings: Signal::new(Vec::new()),
            position: Signal::new(Default::default()),
            size: Signal::new(Default::default()),
            // Search state
            config_revision: Signal::new(0),
            contents_open: Signal::new(false),
            contents_cursor: Signal::new(None),
            palette_query: Signal::new(String::new()),
            palette_cursor: Signal::new(None),
            palette_rows: Signal::new(0),
            palette_open: Signal::new(false),
            search_open: Signal::new(false),
            search_match_count: Signal::new(0),
            search_current_index: Signal::new(0),
            search_initial_text: Signal::new(None),
            search_focus_request: Signal::new(0),
            search_query: Signal::new(None),
            search_matches: Signal::new(Vec::new()),
            pinned_matches: Signal::new(HashMap::new()),
            highlights: Signal::new(Vec::new()),
            highlight_places: Signal::new(HashMap::new()),
            highlight_card: Signal::new(None),
            highlight_card_asks: Signal::new(0),
            pending_scroll_anchor: Signal::new(None),
            pending_scroll_fragment: Signal::new(None),
            current_scroll_anchor: Signal::new(ScrollAnchor::TOP),
            scrolled_to_end: Signal::new(false),
            reload_trigger: Signal::new(0),
            focused_panel: Signal::new(FocusedPanel::Content),
            panel_cursor: Signal::new(None),
            left_hover_active: Signal::new(false),
            sidebar_context_menu: Signal::new(None),
            sidebar_refresh_counter: Signal::new(0),
            visits_revision: Signal::new(0),
            rendered_source: Signal::new(None),
            reading_profile: Signal::new(None),
            changes: Signal::new(Vec::new()),
            page_lenses: Signal::new(Vec::new()),
            overlay_lenses: Signal::new(Vec::new()),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(Theme::default())
    }
}

impl AppState {
    /// Toggle full-width content mode, which lets the markdown body ignore its
    /// max-width and fill the entire content pane.
    pub fn toggle_content_full_width(&mut self) {
        if self.document.read().is_empty() {
            return;
        }
        let was_full_width = *self.content_full_width.read();
        self.content_full_width.set(!was_full_width);
    }

    /// Zoom the content area in by one step.
    pub fn zoom_in(&mut self) {
        self.step_zoom(ZOOM_STEP);
    }

    /// Zoom the content area out by one step.
    pub fn zoom_out(&mut self) {
        self.step_zoom(-ZOOM_STEP);
    }

    /// Restore the content area to its neutral zoom level.
    pub fn zoom_reset(&mut self) {
        self.zoom_level.set(DEFAULT_ZOOM_LEVEL);
    }

    /// Move the content zoom by `delta`, normalizing before and after so the
    /// level stays on the 0.1 grid even if it drifted.
    fn step_zoom(&mut self, delta: f64) {
        let current = normalize_content_zoom(*self.zoom_level.read());
        self.zoom_level.set(normalize_content_zoom(current + delta));
    }

    /// Hold the contents open, or let them go.
    ///
    /// The cursor starts nowhere: the list marks the heading being read on its
    /// own, and a cursor placed on top of that mark before a key has been
    /// pressed would only be a second mark saying the same thing.
    pub fn toggle_contents(&mut self) {
        if *self.contents_open.read() {
            self.close_contents();
        } else {
            self.contents_open.set(true);
            self.contents_cursor.set(None);
        }
    }

    /// Let the palette go.
    pub fn close_palette(&mut self) {
        self.palette_open.set(false);
    }

    /// Let the contents go, and the keys in them with it.
    pub fn close_contents(&mut self) {
        self.contents_open.set(false);
        self.contents_cursor.set(None);
    }

    /// Toggle the palette.
    ///
    /// Every opening starts empty, with the cursor on the row "take me back"
    /// means: the palette is a gesture, and a gesture that remembered the last
    /// one would have to be read before it could be trusted.
    pub fn toggle_palette(&mut self) {
        let open = !*self.palette_open.read();
        if open {
            self.palette_query.set(String::new());
            self.palette_cursor.set(None);
        }
        self.palette_open.set(open);
    }

    /// Toggle the find field in the header
    ///
    /// Note: Does NOT clear search state when closing. Search highlights and
    /// results persist until the user explicitly clears them (via clear button)
    /// or the content changes. This enables the "persistent highlighting" feature.
    pub fn toggle_search(&mut self) {
        if self.document.read().is_empty() {
            return;
        }
        let new_state = !*self.search_open.read();
        self.search_open.set(new_state);
    }

    /// End the search: the field goes, and the temporary highlights go with
    /// it.
    ///
    /// What was pinned stays. It is not this search any more, it is a mark on
    /// the document, and the contents beside the page is where it lives.
    pub fn close_search(&mut self) {
        self.search_open.set(false);
    }

    /// Put away everything that is over the document, and give the keyboard
    /// back to the page.
    ///
    /// What Escape means, in one place: the engine used to spell this out as
    /// a list of signals, which meant every overlay added since had to be
    /// remembered there as well as where it lives.
    pub fn dismiss_overlays(&mut self) {
        self.focus_content();
        self.close_palette();
        self.close_contents();
        self.close_search();
        // Closing the card is what keeps its note: see `HighlightCard`. One
        // still being asked of the page is put away with it.
        self.highlight_card.set(None);
        *self.highlight_card_asks.write() += 1;
    }

    /// Update search results from JavaScript callback (basic count/current only)
    pub fn update_search_results(&mut self, count: usize, current: usize) {
        self.search_match_count.set(count);
        self.search_current_index.set(current);
    }

    /// Update full search results from JavaScript callback (includes match details)
    pub fn update_search_results_full(
        &mut self,
        query: Option<String>,
        count: usize,
        current: usize,
        matches: Vec<SearchMatch>,
    ) {
        self.search_query.set(query);
        self.search_match_count.set(count);
        self.search_current_index.set(current);
        self.search_matches.set(matches);
    }

    /// Open the find field and populate it with the given text
    pub fn open_search_with_text(&mut self, text: Option<String>) {
        // Nothing to search: the welcome page is a list of documents, and the
        // palette is what searches that.
        if self.document.read().is_empty() {
            return;
        }
        // What the field opens with — a selection, usually.
        self.search_initial_text.set(text);
        // Open the field
        self.search_open.set(true);
        // Request focus even if the bar is already open and the text is
        // unchanged — otherwise no signal changes and the input keeps focus
        // wherever it currently is.
        let next = self.search_focus_request.read().wrapping_add(1);
        self.search_focus_request.set(next);
    }

    /// Update pinned search matches from JavaScript callback
    pub fn update_pinned_matches(&mut self, matches: HashMap<PinnedSearchId, Vec<SearchMatch>>) {
        self.pinned_matches.set(matches);
    }

    /// Close the left-sidebar file-tree context menu.
    pub fn close_sidebar_context_menu(&mut self) {
        self.sidebar_context_menu.set(None);
    }

    /// Force the file tree to remount and re-read the filesystem (manual reload
    /// or file-watcher change).
    ///
    /// The palette's file listings go with it, and so does what the Links
    /// face read out of those files: they are a picture of the same folders
    /// taken earlier, and a reader who has just asked for the tree to be
    /// re-read has asked about those too.
    pub fn bump_sidebar_refresh(&mut self) {
        crate::files::forget();
        crate::backlinks::forget();
        let next = self.sidebar_refresh_counter.read().wrapping_add(1);
        self.sidebar_refresh_counter.set(next);
    }
}
