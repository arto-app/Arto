//! A document that cannot be read, and the page once it can be again.

use super::*;
use crate::watcher::FILE_WATCHER;
use arto_types::Location;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tempfile::TempDir;

/// Longer than the watcher holds changes back, with room for a busy
/// machine.
const LIMIT: Duration = Duration::from_secs(15);

/// The page, as far as it is asked to run anything.
struct Page {
    scripts: Rc<RefCell<Vec<String>>>,
}

impl document::Document for Page {
    fn eval(&self, js: String) -> document::Eval {
        self.scripts.borrow_mut().push(js.clone());
        document::NoOpDocument.eval(js)
    }
}

/// A window on a document in a folder of its own. Plain text, which the
/// app keeps nothing of outside the window.
struct Window {
    dom: VirtualDom,
    state: AppState,
    file: PathBuf,
    scripts: Rc<RefCell<Vec<String>>>,
    _dir: TempDir,
}

impl Window {
    async fn reading(text: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let file = dir.path().canonicalize().unwrap().join("notes.txt");
        std::fs::write(&file, text).unwrap();

        #[component]
        fn Root() -> Element {
            use_context_provider(AppState::default);
            rsx! { OpenDocument {} }
        }
        let scripts = Rc::<RefCell<Vec<String>>>::default();
        let page: Rc<dyn document::Document> = Rc::new(Page {
            scripts: scripts.clone(),
        });
        let mut dom = VirtualDom::new(Root).with_root_context(page);
        dom.rebuild_in_place();
        let state = dom.in_scope(ScopeId::APP, || {
            let mut state = consume_context::<AppState>();
            state
                .document
                .set(crate::state::Document::new(file.clone()));
            state
        });
        let mut window = Self {
            dom,
            state,
            file,
            scripts,
            _dir: dir,
        };
        window.shows(text).await;
        window
    }

    fn with_state<T>(&mut self, f: impl FnOnce(&mut AppState) -> T) -> T {
        let mut state = self.state;
        self.dom.in_scope(ScopeId::APP, || f(&mut state))
    }

    fn page(&self) -> String {
        dioxus_ssr::render(&self.dom)
    }

    async fn turn(&mut self) {
        let _ = tokio::time::timeout(Duration::from_millis(20), self.dom.wait_for_work()).await;
        self.dom.render_immediate(&mut dioxus::core::NoOpMutations);
    }

    async fn until(&mut self, what: &str, done: impl Fn(&str) -> bool) {
        let deadline = tokio::time::Instant::now() + LIMIT;
        while !done(&self.page()) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "never {what}: {}",
                self.page()
            );
            self.turn().await;
        }
    }

    async fn shows(&mut self, text: &str) {
        self.until(text, |page| {
            page.contains(text) && !page.contains("file-error")
        })
        .await;
    }

    async fn says_it_cannot_be_read(&mut self) {
        self.until("the error page", |page| page.contains("file-error"))
            .await;
    }

    /// Whatever the window set off has been done, and its watch has started:
    /// a change from here on is one only the watch can tell.
    async fn settles(&mut self) {
        for _ in 0..10 {
            self.turn().await;
        }
        FILE_WATCHER.settled().await;
        for _ in 0..10 {
            self.turn().await;
        }
    }

    /// The document gone with its folder, which leaves nothing to watch: what
    /// reads it again is what the reader does.
    async fn loses_the_folder(&mut self) {
        std::fs::remove_dir_all(self.file.parent().unwrap()).unwrap();
        self.with_state(|state| state.reload_document());
        self.says_it_cannot_be_read().await;
        self.settles().await;
    }

    fn gets_the_folder_back(&self, text: &str) {
        std::fs::create_dir(self.file.parent().unwrap()).unwrap();
        std::fs::write(&self.file, text).unwrap();
    }

    /// The document gone, and the window having found out.
    async fn loses_the_document(&mut self) {
        std::fs::remove_file(&self.file).unwrap();
        self.with_state(|state| state.reload_document());
        self.says_it_cannot_be_read().await;
    }
}

#[tokio::test]
async fn a_document_that_could_not_be_read_is_read_when_reloaded() {
    let mut window = Window::reading("before").await;
    window.loses_the_folder().await;

    window.gets_the_folder_back("after");
    window.with_state(|state| state.reload_document());

    window.shows("after").await;
    let location = Location::from(window.file.clone());
    window.with_state(|state| {
        assert_eq!(state.document().content, DocumentContent::File(location));
    });
}

#[tokio::test]
async fn a_document_that_could_not_be_read_is_read_when_opened_again() {
    let mut window = Window::reading("before").await;
    window.loses_the_folder().await;

    window.gets_the_folder_back("after");
    let location = Location::from(window.file.clone());
    window.with_state(|state| state.show_document(&location));

    window.shows("after").await;
}

#[tokio::test]
async fn a_document_that_could_not_be_read_is_read_when_it_is_back() {
    let mut window = Window::reading("before").await;
    window.loses_the_document().await;
    window.settles().await;

    std::fs::write(&window.file, "after").unwrap();

    window.shows("after").await;
    window.settles().await;
    // And what is written to it from then on is seen again.
    std::fs::write(&window.file, "later still").unwrap();
    window.shows("later still").await;
}

#[tokio::test]
async fn a_change_made_before_the_watch_starts_is_not_missed() {
    let mut window = Window::reading("before").await;
    window.loses_the_document().await;

    // At once, both times: whether the watch has started is a matter of luck.
    std::fs::write(&window.file, "after").unwrap();
    window.shows("after").await;
    std::fs::write(&window.file, "later still").unwrap();
    window.shows("later still").await;
}

#[tokio::test]
async fn a_document_caught_half_written_is_read_once_it_is_whole() {
    let mut window = Window::reading("before").await;
    // Cut inside a character, which is not text.
    std::fs::write(&window.file, &"あ".as_bytes()[..2]).unwrap();
    window.with_state(|state| state.reload_document());
    window.says_it_cannot_be_read().await;
    window.settles().await;

    std::fs::write(&window.file, "あと").unwrap();

    window.shows("あと").await;
}

#[tokio::test]
async fn the_reader_is_put_back_where_they_were() {
    let place = ScrollAnchor {
        line: 42,
        fraction: 0.5,
    };
    let mut window = Window::reading("before").await;
    window.with_state(|state| state.current_scroll_anchor.set(place));
    window.loses_the_document().await;
    // The error page is short, and the page reports the top of it.
    window.with_state(|state| state.current_scroll_anchor.set(ScrollAnchor::TOP));

    window.scripts.borrow_mut().clear();
    std::fs::write(&window.file, "after").unwrap();
    window.with_state(|state| state.reload_document());
    window.shows("after").await;

    let place = serde_json::to_string(&place).unwrap();
    assert!(
        window.scripts.borrow().iter().any(|js| js.contains(&place)),
        "{:?}",
        window.scripts.borrow()
    );
}

#[tokio::test]
async fn another_document_opened_from_the_error_page_is_shown() {
    let mut window = Window::reading("before").await;
    window.loses_the_document().await;
    let other = window.file.with_file_name("other.txt");
    std::fs::write(&other, "another one").unwrap();

    window.with_state(|state| state.show_document(&Location::from(other)));

    window.shows("another one").await;
}
