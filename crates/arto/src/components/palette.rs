use dioxus::prelude::*;
use rust_i18n::t;

use crate::components::document_name::DocumentName;
use crate::components::icon::{Icon, IconName};
use crate::components::matched::Matched;
use crate::fuzzy::{best, Query};
use crate::keybindings::{command_name, Action, COMMAND_ACTIONS};
use crate::state::AppState;
use crate::visits::{Visit, VISITS};
use arto_types::Location;
use std::collections::HashSet;

/// How many rows the palette will draw at once.
///
/// The list is a way back to something read recently, not a browser for the
/// whole history — that is the panel's Recent face, and the last row here
/// says so.
const MAX_ROWS: usize = 40;

/// How many rows each kind contributes to a narrowed list, at most.
///
/// A fuzzy query answers with far more than a literal one does, so without a
/// share each the best-scoring kind would take the whole list: a query that
/// finds forty files would leave no room for the command it also names. The
/// shares add up to more than [`MAX_ROWS`], deliberately — a kind that finds
/// nothing gives its room to the kinds below it.
///
/// They are shares of a *narrowed* list. With nothing typed there is only
/// one kind — the history — and it has the whole of [`MAX_ROWS`]: the
/// palette opens as a way back through what was read, and a dozen rows is
/// not that.
const MAX_COMMANDS: usize = 8;
const MAX_DOCUMENTS: usize = 12;
const MAX_KEPT: usize = 6;
const MAX_FILE_ROWS: usize = 16;

/// One line in the palette.
///
/// Everything the reader can reach shares a list rather than sitting in five,
/// because they are answering one question — "what did I mean?" — and a query
/// that names a command should not have to be typed into a different box from
/// one that names a folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    /// Something to do, named by [`command_name`].
    Command(Action),
    /// Somewhere to go back to.
    Document(Visit),
    /// A document that was kept, whether or not it has been read lately.
    Starred(Location),
    /// A folder to work in.
    Place(Location),
    /// A document under the folder this window is working in, read or not.
    File(Location),
}

impl Row {
    /// The group this row sits under, named in English; [`Row::heading`] is
    /// what the reader sees.
    ///
    /// Short lists read faster than one long one: the eye stops looking for a
    /// command among the documents.
    fn group(&self) -> &'static str {
        match self {
            Self::Command(_) => "Commands",
            Self::Document(_) => "Recent",
            Self::Starred(_) => "Starred",
            Self::Place(_) => "Places",
            Self::File(_) => "Files",
        }
    }

    fn heading(&self) -> String {
        match self {
            Self::Command(_) => t!("palette.group.commands").to_string(),
            Self::Document(_) => t!("palette.group.recent").to_string(),
            Self::Starred(_) => t!("palette.group.starred").to_string(),
            Self::Place(_) => t!("palette.group.places").to_string(),
            Self::File(_) => t!("palette.group.files").to_string(),
        }
    }

    /// The document or folder this row leads to, if it leads anywhere.
    fn location(&self) -> Option<&Location> {
        match self {
            Self::Command(_) => None,
            Self::Document(visit) => Some(&visit.location),
            Self::Starred(location) | Self::Place(location) | Self::File(location) => {
                Some(location)
            }
        }
    }

    fn icon(&self) -> IconName {
        match self {
            Self::Command(_) => IconName::Command,
            Self::Document(_) => IconName::File,
            Self::Starred(_) => IconName::StarFilled,
            Self::Place(_) => IconName::Bookmark,
            Self::File(_) => IconName::FileSearch,
        }
    }

    /// What tells this row apart from every other in the list: a document
    /// can be in the history and starred at once, and is two rows then.
    fn key(&self) -> String {
        match self {
            Self::Command(action) => format!("command:{action}"),
            Self::Document(visit) => format!("document:{}", visit.location),
            Self::Starred(location) => format!("starred:{location}"),
            Self::Place(location) => format!("place:{location}"),
            Self::File(location) => format!("file:{location}"),
        }
    }
}

/// Where the palette's rows come from.
///
/// Every list the palette can draw, gathered by the caller so that the rule
/// turning them into rows stays a function of its arguments — the component
/// reads the app's state, the dispatcher reads the same state again, and
/// [`rows_for`] cannot tell the difference.
/// The documents under the window's folder that what the reader typed
/// names, at most so many, best first: the folder's source, searched, as
/// far as it has answered.
pub type FileSearch<'a> = &'a dyn Fn(&str, usize) -> Vec<Location>;

#[derive(Clone, Copy, Default)]
pub struct Sources<'a> {
    /// The reading history, newest first.
    pub visits: &'a [Visit],
    /// The documents starred.
    pub starred: &'a [Location],
    /// The folders kept.
    pub places: &'a [Location],
    /// The files under the folder this window is in, as far as its source
    /// has searched them.
    pub files: Option<FileSearch<'a>>,
    /// The document this window is showing, which the palette leaves out.
    pub current: Option<&'a Location>,
}

/// The commands `query` names, best first and at most `cap` of them.
///
/// The rule is [`crate::fuzzy`]'s, which is every other list's: sharing it
/// means a query behaves the same whichever kind of row it ends up finding.
///
/// An empty query answers with nothing: the palette opens on the history, and
/// a list of every command the app has would bury the two keystrokes that are
/// the point of opening it.
fn ranked_commands(query: &Query, cap: usize) -> Vec<Action> {
    if query.is_empty() {
        return Vec::new();
    }
    let ranked = COMMAND_ACTIONS.iter().copied().filter_map(|action| {
        let label = command_name(action)?;
        Some((query.rank(&label)?, action))
    });
    best(ranked, cap)
}

/// The whole list for `query`: commands, the history, the stars, the places,
/// and the files under the folder this window is in.
///
/// Commands lead because a typed query that names one names it exactly. The
/// history follows, because that is what the palette opens on and what it is
/// mostly for. The stars and the places come next and only once something is
/// typed: they are short lists the reader already knows by heart, so putting
/// them above an untyped history would push the answer down the screen for
/// nothing. The files come last because they are the longest list and the
/// least particular — everything under the folder, whether or not anyone has
/// ever opened it.
///
/// Within each kind the order is the score's: a fuzzy query matches loosely
/// enough that the answer has to be the first row rather than somewhere in
/// the list.
///
/// The document on screen is in none of them. It is where the reader already
/// is, so a row offering it is a row that does nothing — and, being the
/// newest visit, it would be the row the palette opens on.
pub fn rows_for(sources: Sources<'_>, query: &str) -> Vec<Row> {
    let typed = query;
    let query = Query::new(query);

    let commands = ranked_commands(&query, MAX_COMMANDS)
        .into_iter()
        .map(Row::Command);
    // The history has a share of a narrowed list and the whole of an
    // unnarrowed one, where it is the only kind there is.
    let documents_cap = if query.is_empty() {
        MAX_ROWS
    } else {
        MAX_DOCUMENTS
    };
    let documents = crate::visits::ranked(sources.visits, &query, documents_cap, sources.current)
        .into_iter()
        .cloned()
        .map(Row::Document);
    let stars = kept_locations(sources.starred, &query, sources.current)
        .into_iter()
        .map(Row::Starred);
    // A place is a folder, so the exclusion can never fire here; passing it
    // anyway keeps the two kept lists the same call.
    let folders = kept_locations(sources.places, &query, sources.current)
        .into_iter()
        .map(Row::Place);

    let mut rows: Vec<Row> = commands
        .chain(documents)
        .chain(stars)
        .chain(folders)
        .collect();

    // Last, and against the rows already found: a document that is in the
    // history is offered by the history, and offering it again under another
    // heading would make the list longer without making it wider. The
    // document on screen counts as already offered, which is how it stays out
    // of a list nothing else has had the chance to drop it from.
    let shown: HashSet<&Location> = rows
        .iter()
        .filter_map(Row::location)
        .chain(sources.current)
        .collect();
    let files = files_for(sources.files, typed, &shown);
    rows.extend(files.into_iter().map(Row::File));

    rows.truncate(MAX_ROWS);
    rows
}

/// The starred documents or the kept places a query names, less `except`.
///
/// Nothing until something is typed: these are short lists the reader keeps,
/// and the palette opens on the history.
fn kept_locations(
    locations: &[Location],
    query: &Query,
    except: Option<&Location>,
) -> Vec<Location> {
    if query.is_empty() {
        return Vec::new();
    }
    let ranked = locations
        .iter()
        .filter(|location| Some(*location) != except)
        .filter_map(|location| Some((query.rank_location(location)?, location)));
    best(ranked, MAX_KEPT).into_iter().cloned().collect()
}

/// The files under the window's folder that a query names, less the ones
/// another kind of row already offers.
///
/// Asked for as many more as could be left out, so that leaving them out
/// still leaves the best of the rest.
fn files_for(
    search: Option<FileSearch<'_>>,
    query: &str,
    shown: &HashSet<&Location>,
) -> Vec<Location> {
    let Some(search) = search else {
        return Vec::new();
    };
    search(query, MAX_FILE_ROWS + shown.len())
        .into_iter()
        .filter(|location| !shown.contains(location))
        .take(MAX_FILE_ROWS)
        .collect()
}

/// Everything the palette is offering right now, as its keys and its rows
/// both see it.
///
/// The component draws this and the dispatcher acts on it, so it is one
/// function rather than two that have to agree: a row's index means the same
/// thing to the key that moves onto it and to the click that takes it.
pub fn current_rows(state: &AppState) -> Vec<Row> {
    let visits = VISITS.read();
    let (starred, places) = kept();
    let scope = window_scope(state);
    let all_files = state.sidebar.read().show_all_files;
    let search = |query: &str, limit: usize| match &scope {
        Some(scope) if crate::sources::capabilities(scope).search => {
            crate::sources::search(scope, query, all_files, limit)
        }
        Some(_) | None => Vec::new(),
    };
    let document = state.document.read();
    rows_for(
        Sources {
            visits: &visits.items,
            starred: &starred,
            places: &places,
            files: Some(&search),
            current: document.location(),
        },
        &state.palette_query.read(),
    )
}

/// Where this window is working, which the palette searches: the root
/// that holds the document on screen, from whichever source.
fn window_scope(state: &AppState) -> Option<Location> {
    let current = state.current_location();
    state.sidebar.read().scope_of(current.as_ref())
}

/// Ask for the window's folder to be listed, if it has not been lately.
///
/// Called as the palette opens: a window whose palette is never opened never
/// walks a directory, and one that is opened again a moment later is answered
/// from what the first opening read.
fn ensure_files(state: &AppState) {
    if let Some(scope) = window_scope(state) {
        crate::sources::start_search(&scope, state.sidebar.read().show_all_files);
    }
}

/// Which row the keys act on: the cursor, clamped to the list as it stands.
///
/// A cursor that has not moved yet rests on the first row, which is the
/// document read before this one — the palette does not offer the one on
/// screen, so the quickest gesture in the app, open and press return, goes
/// back rather than nowhere.
pub fn cursor_row(state: &AppState, len: usize) -> usize {
    match *state.palette_cursor.read() {
        None => 0,
        Some(at) => at.min(len.saturating_sub(1)),
    }
}

/// Move the cursor by one row, wrapping at both ends.
///
/// Wrapping costs nothing here: the list is short, and a reader holding the
/// key down should not have to notice where it stops.
pub fn step_cursor(cursor: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (cursor + 1) % len
    } else if cursor == 0 {
        len - 1
    } else {
        cursor - 1
    }
}

/// The quickest way back to something read recently, and the way to reach a
/// command by name.
///
/// It opens on the history rather than on an empty prompt: with nothing
/// typed the rows are the visits, newest first and less the document on
/// screen, so the common gesture is two keys — open, return, and the document
/// read before this one is back. Typing narrows every list the window can
/// offer — the commands, the history, the stars, the places, and the files
/// under the folder this window is in — with one rule, [`crate::fuzzy`]'s, so
/// that a query means the same thing wherever it lands and the best answer is
/// the first row.
///
/// It is mounted only while it is open, so every opening starts with an
/// empty query and the cursor back on the previous document.
#[component]
pub fn Palette() -> Element {
    let mut state = use_context::<AppState>();
    // The query is the window's, because the keys that move through this list
    // are bindings, dispatched from outside the component.
    let query = state.palette_query;
    let mut revision = use_signal(|| 0u32);

    // The folder this window is in, read on the way in rather than on the way
    // up: a window whose palette is never opened never walks a directory.
    use_hook(move || ensure_files(&state));

    use_future(move || async move {
        let mut visited = VISITS.subscribe();
        // Nothing to search is nothing to hear from; the sender is kept so
        // the history is still heard.
        let (_none, nothing) = tokio::sync::broadcast::channel(1);
        let mut listed = window_scope(&state)
            .map(|scope| crate::sources::search_changes(&scope))
            .unwrap_or(nothing);
        loop {
            let changed = tokio::select! {
                result = visited.recv() => result.is_ok(),
                // A scan that finishes while the palette is open is rows the
                // reader is waiting for, so they arrive rather than waiting
                // for the next opening.
                result = listed.recv() => result.is_ok(),
            };
            if !changed {
                break;
            }
            *revision.write() += 1;
        }
    });

    // The list, worked out again only when something it is made of has
    // changed. A memo rather than a line in the draw, because a draw is not
    // the same thing as a change: writing how many rows there are draws
    // again, and so does moving the cursor between them, and ranking every
    // file under the folder a second and third time for one keystroke is
    // most of what the keystroke would cost. The reads below are what it
    // watches — the query, and the numbers that stand for the lists the
    // rows come from.
    let rows = use_memo(move || {
        let _ = revision();
        let _ = state.visits_revision.read();
        current_rows(&state)
    });
    let needle = query();
    let rows = rows();
    // Whether the folder was too large to list whole, and a file row is on
    // screen for the reader to wonder about the completeness of.
    let partial = rows.iter().any(|row| matches!(row, Row::File(_)))
        && window_scope(&state).is_some_and(|scope| {
            crate::sources::search_is_partial(&scope, state.sidebar.read().show_all_files)
        });

    // How long the list is, so the keys that move through it know where it
    // ends. Written every draw; `peek` because writing what one has just read
    // is how an effect wakes itself.
    if *state.palette_rows.peek() != rows.len() {
        state.palette_rows.set(rows.len());
    }

    let current = cursor_row(&state, rows.len());

    let mut close = move || state.close_palette();

    let activate = move |index: usize| {
        crate::keybindings::dispatcher::activate_palette_row(state, index);
    };

    rsx! {
        div {
            class: "palette-backdrop",
            onclick: move |_| close(),

            div {
                class: "palette",
                onclick: move |evt| evt.stop_propagation(),

                div {
                    class: "palette-field",
                    Icon { name: IconName::Search, size: 14 }
                    PaletteField {
                        query,
                        placeholder: t!("palette.placeholder").to_string(),
                    }
                }

                if rows.is_empty() {
                    div {
                        class: "palette-empty",
                        if needle.trim().is_empty() { {t!("palette.empty.nothing_read").to_string()} } else { {t!("palette.empty.no_match").to_string()} }
                    }
                }

                PaletteRows {
                    rows: rows.clone(),
                    current,
                    query: needle.clone(),
                    on_pick: activate,
                }

                // Said once, and only where it changes what the list means: a
                // folder too large to list whole is one where "not here" is
                // not an answer the palette can give. Without a number,
                // because a walk stops for whichever of its bounds it
                // reaches first and the reader would read a count as the
                // one that stopped this one.
                if partial {
                    div {
                        class: "palette-note",
                        {t!("palette.partial").to_string()}
                    }
                }

                div {
                    class: "palette-row palette-row-all",
                    onclick: move |_| {
                        state.show_face(crate::state::Face::Recent);
                        close();
                    },
                    Icon { name: IconName::History, size: 14 }
                    span { class: "palette-row-name", {t!("palette.all_history").to_string()} }
                }
            }
        }
    }
}

/// The field the palette is typed into.
///
/// What is typed, and nothing else: the keys that act on the list under it —
/// move, confirm, close — are bindings like any other, dispatched from the
/// keybinding engine in the `palette` context, so that they can be changed.
///
/// The field is not controlled. Writing the value back on every keystroke is
/// what tears an input method's composition apart, and guarding against that
/// by ignoring what is typed while composing loses the one keystroke that
/// matters: the browser sends the composed word as an ordinary `input` event
/// *before* it says the composition ended, so the confirmed word was the one
/// thing thrown away. Nothing writes to the field — the palette is mounted
/// when it opens and gone when it closes, so it starts empty on its own.
#[component]
pub fn PaletteField(query: Signal<String>, placeholder: String) -> Element {
    let mut state = use_context::<AppState>();
    let mut query = query;

    rsx! {
        input {
            class: "palette-input",
            r#type: "text",
            placeholder,
            autocorrect: "off",
            autocapitalize: "off",
            spellcheck: "false",
            // Focused as it appears: the palette is a keyboard gesture, and
            // one that asked for a click first would not be worth the keystroke.
            onmounted: move |evt: MountedEvent| async move {
                let _ = evt.set_focus(true).await;
            },
            oninput: move |evt| {
                query.set(evt.value());
                // A narrowed list is a new list, so the keys start at the top
                // of it rather than wherever they had reached in the old one.
                state.palette_cursor.set(Some(0));
            },
        }
    }
}

/// The keys that reach `action` without the palette, if it has any.
///
/// Shown on the row so that a command found by name is also, once, a lesson
/// in the shortcut that would have found it faster.
fn shortcut_hint(action: Action) -> Option<String> {
    crate::keybindings::shortcut_hint_for_global_action(&action.to_string())
}

/// The directory a row's document sits in, shortened the way the reader says
/// it.
fn parent_label(location: &Location) -> String {
    crate::sources::local_path(location)
        .map(crate::utils::paths::parent_label)
        .unwrap_or_default()
}

/// What the reader kept, as two lists: the starred documents and the places.
pub fn kept() -> (Vec<Location>, Vec<Location>) {
    let bookmarks = crate::bookmarks::BOOKMARKS.read();
    let kept = |shown: fn(&crate::bookmarks::Bookmark) -> bool| {
        bookmarks
            .items
            .iter()
            .filter(|bookmark| shown(bookmark))
            .map(|bookmark| bookmark.location.clone())
            .collect()
    };
    (
        kept(crate::bookmarks::Bookmark::is_starred_document),
        kept(crate::bookmarks::Bookmark::is_place),
    )
}

/// Drawn here rather than in each screen that offers them, so that the list
/// the welcome page expands in place and the list `Cmd+K` floats over are the same
/// list — the same order, the same rows, the same cursor.
///
/// `query` is passed down rather than matched again from the row: what a
/// fuzzy match answers with is not always visible in the name it found, so
/// each row marks the characters that put it there.
#[component]
pub fn PaletteRows(
    rows: Vec<Row>,
    current: usize,
    #[props(default)] query: String,
    on_pick: EventHandler<usize>,
) -> Element {
    // A word above the first row of each kind. It is what makes a long list
    // read as several short ones, and it costs one row each.
    let headings: Vec<Option<String>> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let first = index == 0 || rows[index - 1].group() != row.group();
            first.then(|| row.heading())
        })
        .collect();

    rsx! {
        div {
            class: "palette-rows",
            for (index, row) in rows.iter().enumerate() {
                if let Some(heading) = &headings[index] {
                    div { class: "palette-group", "{heading}" }
                }
                if let Row::Command(action) = row {
                    div {
                        key: "{row.key()}",
                        class: "palette-row",
                        class: if index == current { "keyboard-focused" },
                        onclick: move |_| on_pick.call(index),
                        Icon { name: row.icon(), size: 14 }
                        span {
                            class: "palette-row-name",
                            Matched {
                                text: command_name(*action).unwrap_or_default(),
                                query: query.clone(),
                            }
                        }
                        span {
                            class: "palette-row-hint",
                            {shortcut_hint(*action).unwrap_or_default()}
                        }
                    }
                } else if let Some(location) = row.location() {
                    PalettePath {
                        key: "{row.key()}",
                        location: location.clone(),
                        icon: row.icon(),
                        current: index == current,
                        query: query.clone(),
                        on_pick: move |_| on_pick.call(index),
                    }
                }
            }
        }
    }
}

/// A row that offers somewhere to go: its name, and the folder it is in.
#[component]
fn PalettePath(
    location: Location,
    icon: IconName,
    current: bool,
    #[props(default)] query: String,
    on_pick: EventHandler<()>,
) -> Element {
    rsx! {
        div {
            class: "palette-row",
            class: if current { "keyboard-focused" },
            title: "{location}",
            onclick: move |_| on_pick.call(()),
            Icon { name: icon, size: 14 }
            span {
                class: "palette-row-name",
                DocumentName { location: location.clone(), query: query.clone() }
            }
            span { class: "palette-row-path", "{parent_label(&location)}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Listing;
    use chrono::Local;
    use std::path::{Path, PathBuf};

    fn local(path: &str) -> Location {
        Location::from(Path::new(path))
    }

    fn visit(path: &str) -> Visit {
        Visit::new(PathBuf::from(path), Local::now())
    }

    #[test]
    fn each_kind_of_row_is_keyed_apart_from_the_others() {
        let path = "/a/b.md";
        let keys: Vec<String> = [
            Row::Command(Action::SearchOpen),
            Row::Document(visit(path)),
            Row::Starred(local(path)),
            Row::Place(local(path)),
            Row::File(local(path)),
        ]
        .iter()
        .map(Row::key)
        .collect();
        assert_eq!(
            keys,
            [
                "command:search.open",
                "document:/a/b.md",
                "starred:/a/b.md",
                "place:/a/b.md",
                "file:/a/b.md",
            ]
        );
    }

    #[test]
    fn each_kind_of_row_has_its_own_icon() {
        let path = "/a/b.md";
        let icons: Vec<IconName> = [
            Row::Command(Action::SearchOpen),
            Row::Document(visit(path)),
            Row::Starred(local(path)),
            Row::Place(local(path)),
            Row::File(local(path)),
        ]
        .iter()
        .map(Row::icon)
        .collect();
        assert_eq!(
            icons,
            [
                IconName::Command,
                IconName::File,
                IconName::StarFilled,
                IconName::Bookmark,
                IconName::FileSearch,
            ]
        );
    }

    #[test]
    fn stepping_wraps_at_both_ends() {
        assert_eq!(step_cursor(0, 3, true), 1);
        assert_eq!(step_cursor(2, 3, true), 0);
        assert_eq!(step_cursor(0, 3, false), 2);
        assert_eq!(step_cursor(1, 3, false), 0);
    }

    #[test]
    fn stepping_an_empty_list_stays_put() {
        assert_eq!(step_cursor(0, 0, true), 0);
        assert_eq!(step_cursor(5, 0, false), 0);
    }

    fn kept_locations() -> (Vec<Location>, Vec<Location>) {
        (
            vec![local("/kept/spec.md")],
            vec![local("/work/spec-project")],
        )
    }

    fn sources<'a>(
        visits: &'a [Visit],
        starred: &'a [Location],
        places: &'a [Location],
    ) -> Sources<'a> {
        Sources {
            visits,
            starred,
            places,
            files: None,
            current: None,
        }
    }

    fn listing(root: &str, files: &[&str]) -> Listing {
        Listing {
            root: PathBuf::from(root),
            all_files: false,
            files: files.iter().map(PathBuf::from).collect(),
            truncated: false,
        }
    }

    #[test]
    fn an_empty_query_lists_the_history_alone() {
        let visits = vec![visit("/docs/README.md"), visit("/docs/CHANGELOG.md")];
        let (starred, places) = kept_locations();
        let listed = listing("/docs", &["/docs/UNREAD.md"]);
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..sources(&visits, &starred, &places)
            },
            "",
        );
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| matches!(row, Row::Document(_))));
    }

    #[test]
    fn an_empty_query_lists_the_history_to_the_end_of_the_screen() {
        // The shares are shares of a narrowed list; unnarrowed, the history
        // is the only kind there is and has the whole of it.
        let visits: Vec<Visit> = (0..MAX_ROWS * 2)
            .map(|at| visit(&format!("/docs/note-{at}.md")))
            .collect();
        let rows = rows_for(sources(&visits, &[], &[]), "");

        assert_eq!(rows.len(), MAX_ROWS);
    }

    #[test]
    fn the_document_on_screen_is_not_the_first_row_back() {
        let visits = vec![visit("/docs/README.md"), visit("/docs/CHANGELOG.md")];
        let rows = rows_for(
            Sources {
                current: Some(&local("/docs/README.md")),
                ..sources(&visits, &[], &[])
            },
            "",
        );

        assert_eq!(rows, vec![Row::Document(visits[1].clone())]);
    }

    #[test]
    fn leaving_the_open_document_out_does_not_shorten_the_history() {
        let visits: Vec<Visit> = (0..MAX_ROWS + 1)
            .map(|at| visit(&format!("/docs/note-{at}.md")))
            .collect();
        let rows = rows_for(
            Sources {
                current: Some(&local("/docs/note-0.md")),
                ..sources(&visits, &[], &[])
            },
            "",
        );

        assert_eq!(rows.len(), MAX_ROWS);
    }

    #[test]
    fn the_open_document_stays_out_of_every_list() {
        let open = local("/work/spec.md");
        let visits = vec![visit("/work/spec.md")];
        let starred = vec![open.clone()];
        let listed = listing("/work", &["/work/spec.md"]);
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                current: Some(&open),
                ..sources(&visits, &starred, &[])
            },
            "spec",
        );

        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn a_query_puts_commands_above_documents() {
        let visits = vec![visit("/docs/printing.md")];
        let rows = rows_for(sources(&visits, &[], &[]), "print");
        assert_eq!(rows[0], Row::Command(Action::FilePrint));
        assert!(matches!(rows[1], Row::Document(_)));
    }

    #[test]
    fn a_query_reaches_the_stars_and_the_places_too() {
        let visits = vec![visit("/docs/spec-notes.md")];
        let (starred, places) = kept_locations();
        let rows = rows_for(sources(&visits, &starred, &places), "spec");

        let groups: Vec<_> = rows.iter().map(|row| row.group()).collect();
        assert_eq!(groups, vec!["Recent", "Starred", "Places"]);
    }

    #[test]
    fn what_the_query_does_not_name_stays_out() {
        let (starred, places) = kept_locations();
        let rows = rows_for(sources(&[], &starred, &places), "nothing like it");
        assert!(rows.is_empty());
    }

    #[test]
    fn a_query_reaches_a_file_nobody_has_opened() {
        let listed = listing("/work", &["/work/docs/architecture.md"]);
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..Sources::default()
            },
            "arch",
        );

        assert_eq!(rows, vec![Row::File(local("/work/docs/architecture.md"))]);
    }

    #[test]
    fn the_files_come_after_everything_the_reader_already_has() {
        let visits = vec![visit("/work/spec-notes.md")];
        let (starred, places) = kept_locations();
        let listed = listing("/work", &["/work/docs/spec-draft.md"]);
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..sources(&visits, &starred, &places)
            },
            "spec",
        );

        let groups: Vec<_> = rows.iter().map(|row| row.group()).collect();
        assert_eq!(groups, vec!["Recent", "Starred", "Places", "Files"]);
    }

    #[test]
    fn a_file_already_offered_is_not_offered_twice() {
        let visits = vec![visit("/work/guide.md")];
        let listed = listing("/work", &["/work/guide.md", "/work/guidelines.md"]);
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..sources(&visits, &[], &[])
            },
            "guide",
        );

        assert_eq!(
            rows,
            vec![
                Row::Document(visits[0].clone()),
                Row::File(local("/work/guidelines.md")),
            ]
        );
    }

    #[test]
    fn the_folder_every_file_shares_does_not_answer_for_them() {
        // Every candidate sits under `/work/reports`, so a query naming the
        // folder alone is naming all of them and none of them.
        let listed = listing(
            "/work/reports",
            &["/work/reports/january.md", "/work/reports/rota.md"],
        );
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..Sources::default()
            },
            "rep",
        );

        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn the_closest_match_leads_its_kind() {
        let visits = vec![visit("/docs/g-u-i-d-e-lines.md"), visit("/docs/guide.md")];
        let rows = rows_for(sources(&visits, &[], &[]), "guide");

        assert_eq!(rows[0], Row::Document(visits[1].clone()));
    }

    #[test]
    fn one_kind_cannot_take_the_whole_list() {
        let files: Vec<String> = (0..MAX_ROWS * 2)
            .map(|at| format!("/work/note-{at}.md"))
            .collect();
        let listed = listing(
            "/work",
            &files.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let visits: Vec<Visit> = (0..MAX_ROWS)
            .map(|at| visit(&format!("/read/note-{at}.md")))
            .collect();
        let rows = rows_for(
            Sources {
                files: Some(&|query: &str, limit: usize| {
                    crate::sources::search_listing(&listed, &Query::new(query), limit)
                }),
                ..sources(&visits, &[], &[])
            },
            "note",
        );

        let files_shown = rows
            .iter()
            .filter(|row| matches!(row, Row::File(_)))
            .count();
        let documents_shown = rows
            .iter()
            .filter(|row| matches!(row, Row::Document(_)))
            .count();
        assert_eq!(documents_shown, MAX_DOCUMENTS);
        assert_eq!(files_shown, MAX_FILE_ROWS);
        assert!(rows.len() <= MAX_ROWS);
    }

    fn commands_for(query: &str) -> Vec<Action> {
        ranked_commands(&Query::new(query), usize::MAX)
    }

    fn names(query: &str) -> Vec<String> {
        commands_for(query)
            .into_iter()
            .filter_map(command_name)
            .collect()
    }

    #[test]
    fn characters_in_order_are_enough_to_name_a_command() {
        assert!(names("close windows").contains(&"Close All Windows".to_string()));
        assert!(names("cw").contains(&"Close All Windows".to_string()));
        assert!(!names("close tabs").contains(&"Close All Windows".to_string()));
    }

    #[test]
    fn nothing_typed_names_no_command() {
        assert!(commands_for("").is_empty());
        assert!(commands_for("   ").is_empty());
    }

    #[test]
    fn the_command_named_most_closely_comes_first() {
        let found = commands_for("close all windows");
        assert_eq!(found.first(), Some(&Action::WindowCloseAllWindows));
    }

    #[test]
    fn commands_that_score_alike_keep_their_listed_order() {
        let found = commands_for("theme set");
        let listed: Vec<Action> = COMMAND_ACTIONS
            .iter()
            .copied()
            .filter(|action| found.contains(action))
            .collect();
        assert_eq!(found, listed);
    }
}
