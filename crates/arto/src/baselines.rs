//! The version of each document the reader last read, so that opening it
//! again can say what has changed since.
//!
//! One version per document, the whole source: the blocks a renderer draws
//! move whenever the renderer changes, and a line of text does not. The
//! versions live with the app's data rather than its caches — see
//! [`crate::utils::data_store`] — each one gzipped under the hash of the
//! document's path. A document larger than [`MAX_DOCUMENT_BYTES`] keeps no
//! version and is shown without changes; past [`MAX_BYTES`] together, the
//! versions read longest ago go first.
//!
//! Not in the visit history, which is written out whole on every visit: a
//! copy of every document read would make each of those writes the size of
//! everything the reader has ever opened.

use crate::tasks::{self, Tick};
use crate::utils::data_store::{evict, record_file_name, touch, write_atomically};
use arto_types::{Location, RemoteLocation};
use chrono::{DateTime, Local};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

mod changes;

pub use changes::*;

/// How much the versions may take on disk, together.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The largest document a version is kept of.
const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;

/// The version of the file format, so an older one is read as missing
/// rather than misread.
const VERSION: u32 = 1;

/// The store the app uses, or `None` where the system names no data
/// directory.
static STORE: LazyLock<Option<Store>> = LazyLock::new(|| {
    dirs::data_local_dir().map(|dir| {
        Store::new(
            dir.join("arto").join("baselines"),
            MAX_BYTES,
            MAX_DOCUMENT_BYTES,
        )
    })
});

/// A moment the version last read may move on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// The document was drawn: opened, or read again after it changed on
    /// disk.
    Rendered,
    /// The reader went to another document, or the document went off the
    /// screen with its window.
    Left,
    /// The reader said they have read what changed.
    MarkedRead,
}

/// Whether the version on screen becomes the one last read at `moment`.
///
/// Leaving a document is what reading it to the end means here: whatever
/// was on screen then has been seen. A document read for the first time is
/// read in full by definition, so there is nothing to mark on it. Being
/// drawn again while it is open moves nothing, so that what changed under
/// the reader stays marked until they leave or say they have read it.
pub fn advances(moment: Moment, has_baseline: bool) -> bool {
    match moment {
        Moment::Rendered => !has_baseline,
        Moment::Left | Moment::MarkedRead => true,
    }
}

/// The version of a document the reader last read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Baseline {
    version: u32,
    #[serde(rename = "path")]
    pub location: Location,
    pub read_at: DateTime<Local>,
    pub source: String,
}

/// The versions, in one directory — and, for documents a driver brought,
/// in memory alone: what a driver returns is never kept as a file another
/// program could open, so those versions last as long as the app runs.
pub(crate) struct Store {
    root: PathBuf,
    max_bytes: u64,
    max_document_bytes: usize,
    mounted: parking_lot::Mutex<HashMap<RemoteLocation, Baseline>>,
}

impl Store {
    pub(crate) fn new(root: PathBuf, max_bytes: u64, max_document_bytes: usize) -> Self {
        Self {
            root,
            max_bytes,
            max_document_bytes,
            mounted: parking_lot::Mutex::new(HashMap::new()),
        }
    }

    /// The version of `document` last read, or `None` when there is none or
    /// it cannot be read.
    pub(crate) fn load(&self, document: &Location) -> Option<Baseline> {
        let path = match document {
            Location::Local(path) => self.file(path),
            Location::Remote(remote) => return self.mounted.lock().get(remote).cloned(),
        };
        let file = fs::File::open(&path).ok()?;
        let mut json = Vec::new();
        GzDecoder::new(file).read_to_end(&mut json).ok()?;
        let baseline = serde_json::from_slice::<Baseline>(&json)
            .ok()
            .filter(|baseline| baseline.version == VERSION)?;
        // Read is use: what was read last is kept longest.
        touch(&path);
        Some(baseline)
    }

    /// Keep `source` as the version of `document` last read.
    ///
    /// Returns whether it was kept: a document past the size limit is not,
    /// and loses the version it had, which no longer says what was read.
    pub(crate) fn advance(&self, document: &Location, source: &str) -> io::Result<bool> {
        let _updating = updating();
        if source.len() > self.max_document_bytes {
            self.forget(document);
            return Ok(false);
        }
        self.keep(&Baseline {
            version: VERSION,
            location: document.clone(),
            read_at: Local::now(),
            source: source.to_string(),
        })?;
        Ok(true)
    }

    /// Tick the task the reader ticked in `document`, which held `before`,
    /// in the version last read as well — when that version has the line as
    /// `before` had it, so the reader has read it.
    ///
    /// The reader's own tick is not news to them; without this, the tick
    /// would be marked as a change on the next draw.
    pub(crate) fn carry_tick(
        &self,
        document: &Location,
        before: &str,
        tick: Tick,
    ) -> io::Result<()> {
        // Held from the read to the write: two windows ticking the same
        // document would otherwise each keep a version with only their own
        // tick in it.
        let _updating = updating();
        let Some(mut baseline) = self.load(document) else {
            return Ok(());
        };
        if tasks::line(&baseline.source, tick.line) != tasks::line(before, tick.line) {
            return Ok(());
        }
        let Ok(source) = tasks::tick(&baseline.source, tick) else {
            return Ok(());
        };
        baseline.source = source;
        self.keep(&baseline)
    }

    fn keep(&self, baseline: &Baseline) -> io::Result<()> {
        let path = match &baseline.location {
            Location::Local(path) => self.file(path),
            Location::Remote(remote) => {
                let mut mounted = self.mounted.lock();
                mounted.insert(remote.clone(), baseline.clone());
                evict_in_memory(&mut mounted, self.max_bytes);
                return Ok(());
            }
        };
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(&serde_json::to_vec(baseline)?)?;
        write_atomically(&path, &gzip.finish()?)?;
        evict(&self.root, self.max_bytes, &path, &[]);
        Ok(())
    }

    /// What changed in `document` since it was last read, now that it is
    /// drawn from `source` — keeping `source` as the version read when there
    /// is none yet.
    pub(crate) fn compare(
        &self,
        document: &Location,
        source: &str,
        ignore_whitespace: bool,
    ) -> Comparison {
        // A document that grew past the limit is shown without changes, and
        // is not compared either: the cost of a diff is what the limit is for.
        if source.len() > self.max_document_bytes {
            self.forget(document);
            return Comparison::default();
        }
        let baseline = self.load(document);
        if advances(Moment::Rendered, baseline.is_some()) {
            if let Err(error) = self.advance(document, source) {
                tracing::warn!(%error, %document, "the version last read was not kept");
            }
        }
        baseline
            .map(|baseline| Comparison {
                changes: changes(&baseline.source, source, ignore_whitespace),
                read_at: Some(baseline.read_at),
            })
            .unwrap_or_default()
    }

    fn forget(&self, document: &Location) {
        let path = match document {
            Location::Local(path) => self.file(path),
            Location::Remote(remote) => {
                self.mounted.lock().remove(remote);
                return;
            }
        };
        if let Err(error) = fs::remove_file(path) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, %document, "the version last read was not deleted");
            }
        }
    }

    fn file(&self, path: &Path) -> PathBuf {
        self.root
            .join(record_file_name(&[&path.to_string_lossy()], "json.gz"))
    }
}

/// Let the versions read longest ago go until the rest are within
/// `max_bytes`.
fn evict_in_memory(mounted: &mut HashMap<RemoteLocation, Baseline>, max_bytes: u64) {
    let mut total: u64 = mounted.values().map(|kept| kept.source.len() as u64).sum();
    while total > max_bytes {
        let Some(oldest) = mounted
            .iter()
            .min_by_key(|(_, kept)| kept.read_at)
            .map(|(at, _)| at.clone())
        else {
            return;
        };
        if let Some(gone) = mounted.remove(&oldest) {
            total -= gone.source.len() as u64;
        }
    }
}

/// Held while a version is replaced, so that one replaced from what was
/// kept before does not undo another replacement in between.
fn updating() -> MutexGuard<'static, ()> {
    static UPDATING: Mutex<()> = Mutex::new(());
    UPDATING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What changed in a document since it was last read, and when that was.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Comparison {
    pub changes: Vec<Change>,
    /// When the version compared with was read; `None` when there was none,
    /// and nothing changed.
    pub read_at: Option<DateTime<Local>>,
}

/// What changed in `document` since it was last read, from the app's store.
pub fn compare(document: &Location, source: &str, ignore_whitespace: bool) -> Comparison {
    STORE
        .as_ref()
        .map(|store| store.compare(document, source, ignore_whitespace))
        .unwrap_or_default()
}

/// Carry the reader's tick into the version of `document` last read, in the
/// app's store; see [`Store::carry_tick`].
pub fn carry_tick(document: &Location, before: &str, tick: Tick) {
    let Some(store) = STORE.as_ref() else {
        return;
    };
    if let Err(error) = store.carry_tick(document, before, tick) {
        tracing::warn!(%error, %document, "the tick was not kept in the version last read");
    }
}

/// Keep `source` as the version of `document` last read, in the app's store.
pub fn advance(document: &Location, source: &str) {
    let Some(store) = STORE.as_ref() else {
        return;
    };
    if let Err(error) = store.advance(document, source) {
        tracing::warn!(%error, %document, "the version last read was not kept");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "/notes/a.md";

    fn local(path: &str) -> Location {
        Location::from(std::path::Path::new(path))
    }

    fn store(dir: &tempfile::TempDir) -> Store {
        Store::new(dir.path().to_path_buf(), MAX_BYTES, MAX_DOCUMENT_BYTES)
    }

    #[test]
    fn a_version_kept_is_there_when_the_document_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        assert!(store(&dir).advance(&local(DOC), "# 読む\n").unwrap());

        let baseline = store(&dir).load(&local(DOC)).unwrap();

        assert_eq!(baseline.source, "# 読む\n");
        assert_eq!(baseline.location, local(DOC));
        assert!(store(&dir).load(&local("/notes/b.md")).is_none());
    }

    #[test]
    fn a_mounted_document_s_version_is_kept_in_memory_and_never_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let mounted = Location::Remote(arto_types::RemoteLocation::new("wiki", "faq"));

        assert!(store.advance(&mounted, "# FAQ\n").unwrap());

        assert_eq!(store.load(&mounted).unwrap().source, "# FAQ\n");
        assert_eq!(
            store
                .compare(&mounted, "# FAQ\nmore\n", false)
                .changes
                .len(),
            1
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_version_kept_again_replaces_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.advance(&local(DOC), "first").unwrap();
        store.advance(&local(DOC), "second").unwrap();

        assert_eq!(store.load(&local(DOC)).unwrap().source, "second");
    }

    #[test]
    fn a_document_past_the_limit_keeps_no_version() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf(), MAX_BYTES, 10);

        assert!(!store.advance(&local(DOC), "longer than ten").unwrap());
        assert!(store.load(&local(DOC)).is_none());
    }

    #[test]
    fn a_document_that_grew_past_the_limit_is_neither_compared_nor_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf(), MAX_BYTES, 10);
        store.advance(&local(DOC), "short").unwrap();

        assert_eq!(
            store.compare(&local(DOC), "much longer now", true).changes,
            []
        );
        assert!(store.load(&local(DOC)).is_none());
    }

    #[test]
    fn versions_past_the_limit_lose_the_one_read_longest_ago() {
        let dir = tempfile::tempdir().unwrap();
        // Characters gzip cannot shrink much, so each file has a known weight.
        let text: String = (0..3000u32)
            .map(|n| char::from_u32(0x4e00 + (n * 7919) % 20000).unwrap())
            .collect();
        let store = Store::new(dir.path().to_path_buf(), 20_000, MAX_DOCUMENT_BYTES);
        for document in ["/a.md", "/b.md", "/c.md"] {
            store.advance(&local(document), &text).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(store.load(&local("/a.md")).is_none());
        assert!(store.load(&local("/c.md")).is_some());
    }

    #[test]
    fn only_leaving_or_marking_read_moves_a_version_on() {
        assert!(advances(Moment::Rendered, false));
        assert!(!advances(Moment::Rendered, true));
        assert!(advances(Moment::Left, true));
        assert!(advances(Moment::MarkedRead, true));
    }

    #[test]
    fn a_document_read_the_first_time_has_nothing_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);

        let first = store.compare(&local(DOC), "one\n", true);
        assert_eq!(first.changes, []);
        assert_eq!(first.read_at, None);
        assert_eq!(store.load(&local(DOC)).unwrap().source, "one\n");
    }

    #[test]
    fn a_document_drawn_again_is_compared_with_the_version_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.advance(&local(DOC), "one\n").unwrap();

        let read_at = store.load(&local(DOC)).unwrap().read_at;

        let first = store.compare(&local(DOC), "one\ntwo\n", true);
        let again = store.compare(&local(DOC), "one\ntwo\nthree\n", true);

        assert_eq!(first.changes, [Change::Added { start: 2, end: 2 }]);
        assert_eq!(again.changes, [Change::Added { start: 2, end: 3 }]);
        // When it was read, so the page can say since when.
        assert_eq!(first.read_at, Some(read_at));
        assert_eq!(again.read_at, Some(read_at));
        assert_eq!(store.load(&local(DOC)).unwrap().source, "one\n");
    }

    #[test]
    fn a_version_that_cannot_be_read_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        fs::write(store.file(Path::new(DOC)), b"not gzip").unwrap();

        assert!(store.load(&local(DOC)).is_none());
    }

    #[test]
    fn a_version_written_with_a_path_reads_back_under_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let json = serde_json::json!({
            "version": VERSION,
            "path": DOC,
            "readAt": Local::now(),
            "source": "text",
        });
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(json.to_string().as_bytes()).unwrap();
        let file = dir.path().join(record_file_name(&[DOC], "json.gz"));
        fs::write(&file, gzip.finish().unwrap()).unwrap();

        let baseline = store.load(&local(DOC)).unwrap();

        assert_eq!(store.file(Path::new(DOC)), file);
        assert_eq!(baseline.location, local(DOC));
        assert_eq!(baseline.source, "text");
    }

    #[test]
    fn a_version_in_another_format_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let json = serde_json::json!({
            "version": VERSION + 1,
            "path": DOC,
            "readAt": Local::now(),
            "source": "text",
        });
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(json.to_string().as_bytes()).unwrap();
        fs::write(store.file(Path::new(DOC)), gzip.finish().unwrap()).unwrap();

        assert!(store.load(&local(DOC)).is_none());
    }

    fn tick(line: usize, checked: bool) -> Tick {
        Tick {
            line,
            column: 1,
            checked,
        }
    }

    #[test]
    fn a_task_the_reader_ticked_is_not_a_change_since_they_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.advance(&local(DOC), "- [ ] a\n- [ ] b\n").unwrap();
        let read_at = store.load(&local(DOC)).unwrap().read_at;

        store
            .carry_tick(&local(DOC), "- [ ] a\n- [ ] b\n", tick(2, true))
            .unwrap();

        let compared = store.compare(&local(DOC), "- [ ] a\n- [x] b\n", true);
        assert_eq!(compared.changes, []);
        assert_eq!(compared.read_at, Some(read_at));
    }

    #[test]
    fn a_tick_on_a_line_the_reader_has_not_read_stays_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        store.advance(&local(DOC), "- [ ] a\n").unwrap();

        // The file gained a task since it was read, and the reader ticked it.
        store
            .carry_tick(&local(DOC), "- [ ] a\n- [ ] new\n", tick(2, true))
            .unwrap();

        assert_eq!(store.load(&local(DOC)).unwrap().source, "- [ ] a\n");
    }

    #[test]
    fn a_tick_on_a_document_never_read_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);

        store
            .carry_tick(&local(DOC), "- [ ] a\n", tick(1, true))
            .unwrap();

        assert!(store.load(&local(DOC)).is_none());
    }
}
