use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};
use dioxus::desktop::tao::window::WindowId;
use dioxus::desktop::{
    Config, DesktopService, WeakDesktopContext, WindowBuilder, WindowCloseBehaviour,
};
use dioxus::prelude::*;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use arto_lsp::WindowKey;
use arto_types::Location;

use crate::state::AppState;

use crate::assets::{main_head, with_asset_protocol};
use crate::components::app::{App, AppProps};
use crate::config::{WindowPositionOffset, CONFIG};
use crate::state::Document;
use crate::theme::Theme;
use crate::utils::screen::get_current_display_bounds;

use super::icon;
use super::index::build_custom_index;
use super::metrics::capture_window_metrics;
use super::settings;

const MAX_POSITION_SHIFT_ATTEMPTS: usize = 20;

/// Create base window config from parameters
/// This config can be further customized with .with_menu(), .with_custom_event_handler(), etc.
pub fn create_main_window_config(params: &CreateMainWindowConfigParams) -> Config {
    let initial_size = params.size;

    with_asset_protocol(Config::new())
        .with_window(icon::apply_app_icon(
            WindowBuilder::new()
                .with_title("Arto")
                .with_position(params.position)
                .with_inner_size(params.size)
                // An unfocused window is ordered in without being made key.
                // tao applies this only to a window it creates visible, so the
                // launch window — which dioxus builds hidden — never sees it;
                // and it is not the last word for the others either, because
                // dioxus shows every window again once its webview reports
                // ready, and on macOS that show makes the window key. Keeping
                // the app itself inactive is what holds the keyboard focus.
                .with_focused(params.focused),
        ))
        // Dioxus/tao can lose the requested inner height on macOS during window
        // construction, so apply the same size once the native window exists.
        .with_on_window(move |window, _| {
            window.set_inner_size(initial_size);
        })
        // Add main style in config. Otherwise the style takes time to load and
        // the window appears unstyled for a brief moment.
        .with_custom_head(main_head())
        // Use a custom index to set the initial theme correctly
        .with_custom_index(build_custom_index(params.theme))
}

/// Parameters for creating a new main window
pub struct CreateMainWindowConfigParams {
    pub directory: Option<PathBuf>, // Auto-detect from the document's file if None
    /// Temporary roots the new window starts with, beside the places.
    ///
    /// Empty for a window opened fresh; a duplicate carries the roots the
    /// window it came from had wandered into. When it is non-empty it stands
    /// in for `directory`, which names a single root.
    pub temps: Vec<PathBuf>,
    pub theme: Theme, // The enum: Auto/Light/Dark
    pub content_full_width: bool,
    pub sidebar_pinned: bool,
    pub sidebar_width: f64,
    pub sidebar_show_all_files: bool,
    pub sidebar_zoom_level: f64,
    pub zoom_level: f64,
    pub size: LogicalSize<u32>,
    pub position: LogicalPosition<i32>,
    /// Put the window exactly at `position`, rather than cascading it clear
    /// of the windows already there.
    ///
    /// The cascade is a courtesy to a reader opening a second window by
    /// hand; a position named on the command line is the whole point of
    /// naming it, and moving the window "helpfully" off it would make the
    /// option useless for placing a window for a screen capture.
    pub exact_position: bool,
    /// Take the keyboard focus once the window exists. `arto --behind` clears
    /// it so the window can appear without interrupting what the user is doing.
    pub focused: bool,
}

impl CreateMainWindowConfigParams {
    /// Get default params from preferences
    /// Note: directory may be None (user hasn't set default_directory)
    pub fn from_preferences(is_first_window: bool) -> Self {
        let directory_pref = settings::get_directory_preference(is_first_window);
        let theme_pref = settings::get_theme_preference(is_first_window);
        let sidebar_pref = settings::get_sidebar_preference(is_first_window);
        let content_full_width = settings::get_content_full_width_preference();
        let zoom_pref = settings::get_zoom_preference(is_first_window);
        let size_pref = settings::get_window_size_preference(is_first_window);
        let position_pref = settings::get_window_position_preference(is_first_window);

        Self {
            directory: directory_pref.directory,
            temps: Vec::new(),
            theme: theme_pref.theme,
            content_full_width,
            sidebar_pinned: sidebar_pref.pinned,
            sidebar_width: sidebar_pref.width,
            sidebar_show_all_files: sidebar_pref.show_all_files,
            sidebar_zoom_level: sidebar_pref.zoom_level,
            zoom_level: zoom_pref.zoom_level,
            size: size_pref.size,
            position: position_pref.position,
            exact_position: false,
            focused: true,
        }
    }

    /// Lay what a launch asked for over what the preferences answered.
    ///
    /// Only the fields the launch named are touched, so `--size` alone still
    /// opens where the preferences say, and an invocation that names none of
    /// them is the invocation that was there before these options existed.
    pub fn with_window_options(mut self, options: &arto_lsp::WindowOptions) -> Self {
        if let Some(position) = options.position {
            self.position = LogicalPosition::new(position.x, position.y);
            self.exact_position = true;
        }
        if let Some(size) = options.size {
            self.size = LogicalSize::new(size.width, size.height);
        }
        if let Some(theme) = options.theme {
            self.theme = theme;
        }
        self
    }
}

impl Default for CreateMainWindowConfigParams {
    fn default() -> Self {
        let is_first_window = !has_any_main_windows();
        Self::from_preferences(is_first_window)
    }
}

thread_local! {
    static MAIN_WINDOWS: RefCell<Vec<WeakDesktopContext>> = const { RefCell::new(Vec::new()) };
    static LAST_FOCUSED_WINDOW: RefCell<Option<WindowId>> = const { RefCell::new(None) };
    static WINDOW_STATES: RefCell<HashMap<WindowId, AppState>> = RefCell::new(HashMap::new());
    /// What a window is called on the wire.
    static WINDOW_KEYS: RefCell<HashMap<WindowId, WindowKey>> = RefCell::new(HashMap::new());
    /// Never goes back, so a key never names a second window.
    static NEXT_WINDOW_KEY: Cell<u32> = const { Cell::new(1) };
}

/// The window a client named, if it is still open.
pub fn window_for_key(key: WindowKey) -> Option<WindowId> {
    WINDOW_KEYS.with(|keys| {
        keys.borrow()
            .iter()
            .find_map(|(window_id, named)| (*named == key).then_some(*window_id))
    })
}

/// What this window is called on the wire, if it has been named.
///
/// Does not assign one: asking about a window that is gone would otherwise
/// put a dead id back in the table and spend a number for nothing.
pub fn window_key_of(window_id: WindowId) -> Option<WindowKey> {
    WINDOW_KEYS.with(|keys| keys.borrow().get(&window_id).copied())
}

/// What this window is called on the wire, assigning a name if it has none.
pub fn window_key(window_id: WindowId) -> WindowKey {
    if let Some(key) = WINDOW_KEYS.with(|keys| keys.borrow().get(&window_id).copied()) {
        return key;
    }
    let key = WindowKey(NEXT_WINDOW_KEY.with(|next| {
        let value = next.get();
        next.set(value + 1);
        value
    }));
    WINDOW_KEYS.with(|keys| keys.borrow_mut().insert(window_id, key));
    key
}

fn forget_window_key(window_id: WindowId) {
    WINDOW_KEYS.with(|keys| keys.borrow_mut().remove(&window_id));
}

/// List all active (upgraded) main window contexts
pub fn list_main_windows() -> Vec<Rc<DesktopService>> {
    MAIN_WINDOWS.with(|windows| {
        windows
            .borrow()
            .iter()
            .filter_map(|w| w.upgrade())
            .collect()
    })
}

/// List all visible main window handles
///
/// Returns window handles for all visible main windows.
/// Callers can access window properties (id, title, position, size) via the handle.
pub fn list_visible_main_windows() -> Vec<Rc<DesktopService>> {
    list_main_windows()
        .into_iter()
        .filter(|ctx| ctx.window.is_visible())
        .collect()
}

/// Whether this window is one anybody can see.
///
/// With `WindowCloseBehaviour::WindowHides` a closed window is still in
/// `MAIN_WINDOWS` with its state intact, so "still registered" is not the
/// same question.
pub fn is_visible_main_window(window_id: WindowId) -> bool {
    list_visible_main_windows()
        .iter()
        .any(|context| context.window.id() == window_id)
}

pub fn register_main_window(handle: WeakDesktopContext) {
    // A window that never takes the focus never reports one, so seed
    // `LAST_FOCUSED_WINDOW` with the first window that registers. Without it
    // a window opened behind the frontmost app is invisible to
    // `FileOpenBehavior::LastFocused` and to reopen handling, both of which
    // would then create a duplicate window instead of reusing this one.
    if let Some(context) = handle.upgrade() {
        LAST_FOCUSED_WINDOW.with(|last| {
            let mut last = last.borrow_mut();
            if last.is_none() {
                *last = Some(context.window.id());
            }
        });
    }

    MAIN_WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        windows.retain(|w| w.upgrade().is_some());
        if !windows.iter().any(|w| w.ptr_eq(&handle)) {
            windows.push(handle);
        }
    });
}

/// Checks if there are any visible main windows.
///
/// Note: With WindowCloseBehaviour::WindowHides, closed windows remain in memory
/// with valid weak references but are not visible. We must check visibility to
/// avoid sending events (e.g., FILE_OPEN_BROADCAST) to hidden windows, which would
/// be invisible to users.
pub fn has_any_main_windows() -> bool {
    !list_visible_main_windows().is_empty()
}

/// Focus a specific window by its ID
/// Returns true if the window was found and focused
///
/// Also updates `LAST_FOCUSED_WINDOW` so that `get_last_focused_window()`
/// returns the correct value for intersection priority.
pub fn focus_window(window_id: WindowId) -> bool {
    list_main_windows()
        .into_iter()
        .find(|ctx| ctx.window.id() == window_id)
        .map(|ctx| {
            ctx.window.set_focus();
            update_last_focused_window(window_id);
            true
        })
        .unwrap_or(false)
}

/// Show and focus the first hidden main window (typically the MainApp window)
///
/// Returns true if a hidden window was found and shown, false otherwise.
/// This is used when handling reopen events (e.g., dock clicks) to restore
/// hidden windows instead of creating new ones.
pub fn show_and_focus_hidden_window() -> bool {
    let all_windows = list_main_windows();
    let visible_window_ids: std::collections::HashSet<WindowId> = list_visible_main_windows()
        .iter()
        .map(|ctx| ctx.window.id())
        .collect();

    all_windows
        .into_iter()
        .find(|ctx| !visible_window_ids.contains(&ctx.window.id()))
        .map(|ctx| {
            ctx.window.set_visible(true);
            ctx.window.set_focus();
            update_last_focused_window(ctx.window.id());
            true
        })
        .unwrap_or(false)
}

pub fn close_all_main_windows() {
    let windows = list_main_windows();
    windows.iter().for_each(|w| w.close());
    // Do not clear MAIN_WINDOWS: the MainApp window is configured with
    // WindowCloseBehaviour::WindowHides, so close() will typically hide it
    // instead of destroying it, while other windows may be destroyed on close.
    // Dead entries are pruned naturally by register_main_window().
}

/// Shutdown all app windows and allow the event loop to exit.
///
/// This is intended for app-level termination (e.g. SIGINT/SIGTERM). It differs
/// from `close_all_main_windows()` by forcing all main windows to use
/// `WindowCloseBehaviour::WindowCloses` so the hidden MainApp window is actually
/// destroyed and the process can exit on last window close.
pub fn shutdown_all_windows() -> usize {
    super::child::close_all_child_windows();

    let windows = list_main_windows();
    windows.iter().for_each(|w| {
        w.set_close_behavior(WindowCloseBehaviour::WindowCloses);
        w.close();
    });
    windows.len()
}

// ============================================================================
// Shared helpers for window creation (used by both sync and async paths)
// ============================================================================

/// Resolve the directory to root the file explorer at for a new window.
///
/// Priority: explicit directory (config default or explicitly requested) → parent
/// of an explicitly opened file.
///
/// Returns `None` when no directory is configured and no file was explicitly
/// opened. In that case the sidebar renders its empty/welcome state instead of
/// scanning an arbitrary directory (e.g. the user's home), which on macOS would
/// trigger unnecessary TCC permission prompts.
pub(crate) fn resolve_directory(
    params_directory: Option<PathBuf>,
    document: &Document,
) -> Option<PathBuf> {
    params_directory.or_else(|| {
        document.location().and_then(|location| match location {
            Location::Local(path) => path.parent().map(|parent| parent.to_path_buf()),
            Location::Remote(_) => None,
        })
    })
}

/// Compute the shifted position for a new window, avoiding overlap with existing windows.
fn compute_shifted_position(params: &CreateMainWindowConfigParams) -> LogicalPosition<i32> {
    if params.exact_position {
        return params.position;
    }
    let position_offset = CONFIG.read().window_position.position_offset;
    let (screen_origin, screen_size) = get_current_display_bounds()
        .unwrap_or_else(|| (LogicalPosition::new(0, 0), LogicalSize::new(1000, 800)));
    let occupied = list_main_window_positions();
    let result = shift_position_if_needed(
        params.position,
        params.size,
        position_offset,
        screen_origin,
        screen_size,
        &occupied,
    );
    tracing::debug!(
        screen_size=?screen_size,
        position_offset=?position_offset,
        resolved_position=?params.position,
        shifted_position=?result,
        "Shifted position is calculated"
    );
    result
}

/// Build VirtualDom and Config for a new main window.
fn build_window_dom_and_config(
    document: Document,
    mut params: CreateMainWindowConfigParams,
) -> (VirtualDom, Config) {
    let temps = if params.temps.is_empty() {
        resolve_directory(params.directory.take(), &document)
            .into_iter()
            .collect()
    } else {
        std::mem::take(&mut params.temps)
    };
    let shifted_position = compute_shifted_position(&params);

    let dom = VirtualDom::new_with_props(
        App,
        AppProps {
            document,
            temps,
            theme: params.theme,
            content_full_width: params.content_full_width,
            sidebar_pinned: params.sidebar_pinned,
            sidebar_width: params.sidebar_width,
            sidebar_show_all_files: params.sidebar_show_all_files,
            sidebar_zoom_level: params.sidebar_zoom_level,
            zoom_level: params.zoom_level,
        },
    );

    let params_with_shift = CreateMainWindowConfigParams {
        position: shifted_position,
        ..params
    };

    // with_menu(None) prevents child window from taking over the main window's menu
    let config = create_main_window_config(&params_with_shift).with_menu(None);

    (dom, config)
}

// ============================================================================
// Synchronous (fire-and-forget) window creation
// ============================================================================

/// Create a new main window synchronously (fire-and-forget).
///
/// The window is created by the Tao event loop on the next iteration.
/// The App component self-registers via `register_main_window()`.
///
/// IMPORTANT: Must be called on the main thread (event loop thread).
pub fn create_main_window_sync(
    desktop: &Rc<DesktopService>,
    document: Document,
    params: CreateMainWindowConfigParams,
) {
    let (dom, config) = build_window_dom_and_config(document, params);

    // Fire-and-forget: PendingDesktopContext is dropped, but window still gets created.
    // new_window() synchronously pushes PendingWebview and sends NewWindow event.
    let _pending = desktop.new_window(dom, config);
}

/// Get any live main window's DesktopService.
///
/// Used to access `new_window()` from outside Dioxus component context
/// (e.g., from `with_custom_event_handler`). All DesktopService instances
/// share the same `SharedContext`, so any window works.
pub fn get_any_main_window() -> Option<Rc<DesktopService>> {
    MAIN_WINDOWS.with(|windows| windows.borrow().iter().find_map(|w| w.upgrade()))
}

pub fn update_last_focused_window(window_id: WindowId) {
    LAST_FOCUSED_WINDOW.with(|last| *last.borrow_mut() = Some(window_id));
}

/// Move, resize and repaint a window that is already open.
///
/// The counterpart of [`CreateMainWindowConfigParams::with_window_options`]
/// for the window a launch reuses rather than creates: the same options,
/// applied to a window that already has a position, a size and a theme.
/// Only what the launch named is touched.
pub fn apply_window_options(window_id: WindowId, options: &arto_lsp::WindowOptions) {
    if options.is_empty() {
        return;
    }

    if let Some(context) = list_main_windows()
        .into_iter()
        .find(|context| context.window.id() == window_id)
    {
        if let Some(position) = options.position {
            context
                .window
                .set_outer_position(LogicalPosition::new(position.x, position.y));
        }
        if let Some(size) = options.size {
            context
                .window
                .set_inner_size(LogicalSize::new(size.width, size.height));
        }
    }

    if let Some(theme) = options.theme {
        if let Some(state) = get_window_state(window_id) {
            let mut current_theme = state.current_theme;
            current_theme.set(theme);
        }
    }
}

// ============================================================================
// WindowId → AppState mapping
// ============================================================================

/// Register AppState for a window.
/// Called when a window is created to enable direct state access.
pub fn register_window_state(window_id: WindowId, state: AppState) {
    WINDOW_STATES.with(|states| {
        states.borrow_mut().insert(window_id, state);
    });
    // Named here rather than on first use, so keys run in the order the
    // windows opened.
    let _ = window_key(window_id);
}

/// Unregister AppState when window closes.
/// Called in use_drop to clean up the mapping.
pub fn unregister_window_state(window_id: WindowId) {
    WINDOW_STATES.with(|states| {
        states.borrow_mut().remove(&window_id);
    });
    forget_window_key(window_id);
}

/// Get AppState by WindowId.
///
/// Windows are registered via `register_window_state()` during App component
/// initialization (in `use_context_provider`), and automatically unregistered
/// via `unregister_window_state()` when the window closes (in `use_drop`).
///
/// Returns None if the window is not registered in the WINDOW_STATES mapping.
pub fn get_window_state(window_id: WindowId) -> Option<AppState> {
    WINDOW_STATES.with(|states| states.borrow().get(&window_id).copied())
}

/// Get the last focused window's AppState.
///
/// This provides O(1) access to the last focused window's state via the
/// WINDOW_STATES mapping, enabling direct reads from AppState Signals.
///
/// Returns None if no window is focused or if the window is not registered.
pub fn get_last_focused_window_state() -> Option<AppState> {
    get_last_focused_window().and_then(get_window_state)
}

pub(crate) fn get_last_focused_window() -> Option<WindowId> {
    LAST_FOCUSED_WINDOW.with(|last| *last.borrow())
}

fn list_main_window_positions() -> Vec<LogicalPosition<i32>> {
    list_main_windows()
        .iter()
        .map(|ctx| {
            let metrics = capture_window_metrics(&ctx.window);
            LogicalPosition::new(metrics.position.x, metrics.position.y)
        })
        .collect()
}

fn shift_position_if_needed(
    base: LogicalPosition<i32>,
    window_size: LogicalSize<u32>,
    offset: WindowPositionOffset,
    screen_origin: LogicalPosition<i32>,
    screen_size: LogicalSize<u32>,
    occupied: &[LogicalPosition<i32>],
) -> LogicalPosition<i32> {
    if offset.x == 0 && offset.y == 0 {
        return base;
    }
    let min_x = screen_origin.x;
    let min_y = screen_origin.y;
    let max_x = (screen_origin.x + screen_size.width as i32 - window_size.width as i32).max(min_x);
    let max_y =
        (screen_origin.y + screen_size.height as i32 - window_size.height as i32).max(min_y);
    let mut position = LogicalPosition::new(base.x.clamp(min_x, max_x), base.y.clamp(min_y, max_y));
    let mut offset_x = offset.x;
    let mut offset_y = offset.y;
    for attempt in 0..MAX_POSITION_SHIFT_ATTEMPTS {
        // Heuristic: avoid identical/nearby top-left positions rather than full rect overlap.
        let x_half = offset_x.abs().max(1) / 2;
        let y_half = offset_y.abs().max(1) / 2;
        let x_min = position.x - x_half;
        let x_max = position.x + x_half;
        let y_min = position.y - y_half;
        let y_max = position.y + y_half;
        if !occupied.iter().any(|existing| {
            existing.x >= x_min && existing.x <= x_max && existing.y >= y_min && existing.y <= y_max
        }) {
            break;
        }
        let mut next_x = position.x + offset_x;
        let mut next_y = position.y + offset_y;
        if next_x < min_x || next_x > max_x {
            offset_x = -offset_x;
            next_x = position.x + offset_x;
        }
        if next_y < min_y || next_y > max_y {
            offset_y = -offset_y;
            next_y = position.y + offset_y;
        }
        position = LogicalPosition::new(next_x.clamp(min_x, max_x), next_y.clamp(min_y, max_y));

        // Log warning if we've reached the limit
        if attempt == MAX_POSITION_SHIFT_ATTEMPTS - 1 {
            tracing::warn!(
                "Window position shift reached maximum attempts ({}), windows may overlap",
                MAX_POSITION_SHIFT_ATTEMPTS
            );
        }
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::desktop::tao::dpi::{LogicalPosition, LogicalSize};

    /// Params that name nothing, so a test can see exactly what an option
    /// changed and what it left alone.
    fn blank_params() -> CreateMainWindowConfigParams {
        CreateMainWindowConfigParams {
            directory: None,
            temps: Vec::new(),
            theme: Theme::Auto,
            content_full_width: false,
            sidebar_pinned: false,
            sidebar_width: 280.0,
            sidebar_show_all_files: false,
            sidebar_zoom_level: 1.0,
            zoom_level: 1.0,
            size: LogicalSize::new(1000, 800),
            position: LogicalPosition::new(50, 50),
            exact_position: false,
            focused: true,
        }
    }

    #[test]
    fn an_invocation_that_named_nothing_leaves_every_preference_alone() {
        let params = blank_params().with_window_options(&arto_lsp::WindowOptions::default());
        assert_eq!(params.position, LogicalPosition::new(50, 50));
        assert_eq!(params.size, LogicalSize::new(1000, 800));
        assert_eq!(params.theme, Theme::Auto);
        assert!(!params.exact_position);
    }

    #[test]
    fn each_option_replaces_only_its_own_preference() {
        let params = blank_params().with_window_options(&arto_lsp::WindowOptions {
            size: Some(arto_lsp::WindowExtent {
                width: 1400,
                height: 920,
            }),
            ..Default::default()
        });
        assert_eq!(params.size, LogicalSize::new(1400, 920));
        // `--size` alone still opens where the preferences say.
        assert_eq!(params.position, LogicalPosition::new(50, 50));
        assert_eq!(params.theme, Theme::Auto);
    }

    #[test]
    fn a_named_position_is_exact() {
        let params = blank_params().with_window_options(&arto_lsp::WindowOptions {
            position: Some(arto_lsp::WindowPoint { x: 120, y: 64 }),
            ..Default::default()
        });
        assert_eq!(params.position, LogicalPosition::new(120, 64));
        // The cascade that keeps hand-opened windows from stacking would
        // undo the placement, which is the whole point of naming it.
        assert!(params.exact_position);
        assert_eq!(
            compute_shifted_position(&params),
            LogicalPosition::new(120, 64)
        );
    }

    #[test]
    fn a_named_theme_replaces_the_configured_one() {
        let params = blank_params().with_window_options(&arto_lsp::WindowOptions {
            theme: Some(Theme::Dark),
            ..Default::default()
        });
        assert_eq!(params.theme, Theme::Dark);
    }

    #[test]
    fn test_resolve_directory_none_when_no_config_and_no_file() {
        // Blank config (no explicit directory) with no document must yield
        // None so the sidebar shows its empty state instead of scanning an
        // arbitrary directory such as the user's home.
        let document = Document::default();
        assert_eq!(resolve_directory(None, &document), None);
    }

    #[test]
    fn test_resolve_directory_uses_explicit_directory() {
        let document = Document::default();
        let explicit = PathBuf::from("/explicit/dir");
        assert_eq!(
            resolve_directory(Some(explicit.clone()), &document),
            Some(explicit)
        );
    }

    #[test]
    fn test_resolve_directory_falls_back_to_opened_file_parent() {
        // Opening a file explicitly (no configured directory) roots the sidebar
        // at the file's parent directory.
        let document = Document::new(PathBuf::from("/some/project/README.md"));
        assert_eq!(
            resolve_directory(None, &document),
            Some(PathBuf::from("/some/project"))
        );
    }

    #[test]
    fn test_resolve_directory_prefers_explicit_over_file_parent() {
        let document = Document::new(PathBuf::from("/some/project/README.md"));
        let explicit = PathBuf::from("/explicit/dir");
        assert_eq!(
            resolve_directory(Some(explicit.clone()), &document),
            Some(explicit)
        );
    }

    #[test]
    fn test_shift_position_if_needed_no_offset() {
        let base = LogicalPosition::new(10, 10);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(100, 100),
            WindowPositionOffset { x: 0, y: 0 },
            LogicalPosition::new(0, 0),
            LogicalSize::new(500, 500),
            &[],
        );
        assert_eq!(result, base);
    }

    #[test]
    fn test_shift_position_if_needed_shifts_when_occupied() {
        let base = LogicalPosition::new(0, 0);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(50, 50),
            WindowPositionOffset { x: 20, y: 20 },
            LogicalPosition::new(0, 0),
            LogicalSize::new(200, 200),
            &[base],
        );
        assert_eq!(result, LogicalPosition::new(20, 20));
    }

    #[test]
    fn test_shift_position_if_needed_bounces_on_bounds() {
        let base = LogicalPosition::new(50, 50);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(50, 50),
            WindowPositionOffset { x: 20, y: 20 },
            LogicalPosition::new(0, 0),
            LogicalSize::new(100, 100),
            &[base],
        );
        assert_eq!(result, LogicalPosition::new(30, 30));
    }

    #[test]
    fn test_shift_position_if_needed_with_oversized_window_width() {
        let base = LogicalPosition::new(10, 10);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(500, 50),
            WindowPositionOffset { x: 20, y: 20 },
            LogicalPosition::new(0, 0),
            LogicalSize::new(100, 100),
            &[base],
        );
        assert_eq!(result, LogicalPosition::new(0, 30));
    }

    #[test]
    fn test_shift_position_if_needed_with_oversized_window() {
        let base = LogicalPosition::new(10, 10);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(500, 500),
            WindowPositionOffset { x: 20, y: 20 },
            LogicalPosition::new(0, 0),
            LogicalSize::new(100, 100),
            &[base],
        );
        assert_eq!(result, LogicalPosition::new(0, 0));
    }

    #[test]
    fn test_shift_position_if_needed_with_negative_origin() {
        let base = LogicalPosition::new(-240, 20);
        let result = shift_position_if_needed(
            base,
            LogicalSize::new(100, 100),
            WindowPositionOffset { x: 20, y: 20 },
            LogicalPosition::new(-300, -200),
            LogicalSize::new(200, 200),
            &[base],
        );
        assert_eq!(result, LogicalPosition::new(-240, -100));
    }
}
