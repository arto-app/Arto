use super::{Failure, SourceChange, Titles};
use crate::config::Mount;
use crate::utils::data_store::Shared;
use arto_driver::{
    Capabilities, ChangedParams, Client, ClientError, Entry, EntryKind, Fetched, ReadResult,
};
use arto_types::{Location, RemoteLocation};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// What a driver's change notices are handed to.
pub type OnChanged = Box<dyn Fn(ChangedParams) + Send + 'static>;

/// A session with a driver that has been started but not yet initialized,
/// and the process it runs in, when there is one.
pub struct Connection {
    pub client: Client,
    /// What `initialize` hands the driver: the mount's settings, and its
    /// secret when it has one.
    pub settings: serde_json::Value,
    pub process: Option<Box<dyn DriverProcess>>,
}

/// The process a driver runs in, as far as stopping it goes.
pub trait DriverProcess: Send + 'static {
    /// Whether it has exited, without waiting; one that has is reaped.
    fn has_exited(&mut self) -> bool;
    fn kill(&mut self);
    /// Wait for it to exit, and reap it.
    fn wait(&mut self);
}

impl DriverProcess for Child {
    fn has_exited(&mut self) -> bool {
        // An error says nothing can be learned of it any more; waiting on
        // it would learn no more either.
        !matches!(self.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        if let Err(error) = Child::kill(self) {
            tracing::debug!(%error, "The driver could not be killed");
        }
    }

    fn wait(&mut self) {
        let _ = Child::wait(self);
    }
}

/// A driver that answered `initialize`: its session, the top of its
/// source, what it can do, and its process.
type Started = (Client, Entry, Capabilities, Option<Box<dyn DriverProcess>>);
type Connecting = (Client, Option<Box<dyn DriverProcess>>);

/// How long a driver told the session is over is given to exit before it
/// is killed.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// Starts a mount's driver.
pub trait Connector: Send + Sync + 'static {
    /// Start the driver `mount` names, handing what it says changed to
    /// `on_changed`. The error is why it could not be started.
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, Failure>;
}

/// How far a mount's driver has come.
#[derive(Debug, Clone, PartialEq)]
pub enum MountStatus {
    /// Not asked for anything yet.
    Idle,
    Starting,
    /// Answering, with the top of its source.
    Ready(Entry),
    Failed(Failure),
}

enum Status {
    Idle,
    Starting,
    Ready {
        /// Which start of the slot this session came from.
        session: u64,
        client: Client,
        root: Entry,
        capabilities: Capabilities,
        process: Option<Box<dyn DriverProcess>>,
    },
    Failed(Failure),
}

/// What is held of the entries under a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    Ready(Vec<Entry>),
    /// The driver could not list them; asked again once something changes.
    Failed(Failure),
    /// Not asked for yet, or forgotten since.
    Unknown,
}

struct Slot {
    mount: Mount,
    /// Held while the driver is being started, so a second request waits
    /// for that start instead of starting another driver.
    starting: Mutex<()>,
    status: Mutex<Status>,
    /// How many times starting has been tried, which tells a request that
    /// waited on a start that failed from one that came after it.
    attempts: AtomicU64,
    /// The driver being started, from when it is connected until it has
    /// answered `initialize`, so that stopping the slot meanwhile can shut
    /// it down — and wait for that — rather than leave it to the start.
    connecting: Mutex<Option<Connecting>>,
    /// How many times the slot was stopped. A start that finds it moved
    /// was stopped while it ran, and its session is shut down, not kept.
    stops: AtomicU64,
}

/// What is known about a key, from whatever answer last named it.
#[derive(Debug, Clone, Default)]
struct Known {
    title: Option<String>,
    kind: Option<EntryKind>,
    url: Option<String>,
}

#[derive(Default)]
struct Cache {
    children: HashMap<RemoteLocation, Vec<Entry>>,
    /// Listings the driver refused, kept as refused until something changes.
    failed: HashMap<RemoteLocation, Failure>,
    documents: HashMap<RemoteLocation, ReadResult>,
    known: HashMap<RemoteLocation, Known>,
    parents: HashMap<RemoteLocation, RemoteLocation>,
    /// How many times what was kept for a key, and for a whole mount, has
    /// been dropped. An answer asked for before a drop is out of date by
    /// the time it comes, and is not kept.
    turns: HashMap<RemoteLocation, u64>,
    mount_turns: HashMap<String, u64>,
}

/// When an answer was asked for, as [`Cache::stamp`] tells it.
type Stamp = (u64, u64);

impl Cache {
    fn stamp(&self, at: &RemoteLocation) -> Stamp {
        (
            self.mount_turns.get(&at.mount).copied().unwrap_or_default(),
            self.turns.get(at).copied().unwrap_or_default(),
        )
    }

    fn drop_key(&mut self, at: &RemoteLocation) {
        *self.turns.entry(at.clone()).or_default() += 1;
    }

    fn drop_mount(&mut self, mount: &str) {
        *self.mount_turns.entry(mount.to_string()).or_default() += 1;
    }

    fn forget(&mut self, change: &SourceChange) {
        if change.keys.is_empty() {
            self.children.retain(|at, _| at.mount != change.mount);
            self.failed.retain(|at, _| at.mount != change.mount);
            self.documents.retain(|at, _| at.mount != change.mount);
            self.drop_mount(&change.mount);
            return;
        }
        for key in &change.keys {
            let at = RemoteLocation::new(&change.mount, key);
            self.children.remove(&at);
            self.failed.remove(&at);
            self.documents.remove(&at);
            self.drop_key(&at);
        }
    }

    fn forget_listings(&mut self, mount: &str) {
        self.children.retain(|at, _| at.mount != mount);
        self.failed.retain(|at, _| at.mount != mount);
        self.drop_mount(mount);
    }

    fn forget_mount(&mut self, mount: &str) {
        self.drop_mount(mount);
        self.children.retain(|at, _| at.mount != mount);
        self.failed.retain(|at, _| at.mount != mount);
        self.documents.retain(|at, _| at.mount != mount);
        self.known.retain(|at, _| at.mount != mount);
        self.parents.retain(|at, _| at.mount != mount);
    }
}

struct Inner {
    connector: Box<dyn Connector>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    cache: Mutex<Cache>,
    titles: Shared<Titles>,
    changed: broadcast::Sender<SourceChange>,
    grace: Duration,
    /// Names every session the registry starts, across every slot it has
    /// had, so a late word about an old session never names a newer one —
    /// not even one of a slot that replaced its own.
    sessions: AtomicU64,
}

/// The mounted sources: their drivers, started when first needed, and what
/// they answered.
///
/// Every method that asks a driver blocks until it answers; the app calls
/// them off the UI thread.
#[derive(Clone)]
pub struct Registry {
    inner: Arc<Inner>,
}

impl Registry {
    pub(crate) fn new(connector: impl Connector, titles: Shared<Titles>) -> Self {
        Self {
            inner: Arc::new(Inner {
                connector: Box::new(connector),
                slots: Mutex::new(HashMap::new()),
                cache: Mutex::new(Cache::default()),
                titles,
                changed: broadcast::channel(64).0,
                grace: EXIT_GRACE,
                sessions: AtomicU64::new(0),
            }),
        }
    }

    /// Give a driver told to exit `grace` to do so before it is killed.
    #[cfg(test)]
    pub fn with_grace(self, grace: Duration) -> Self {
        let mut inner = Arc::into_inner(self.inner).expect("a registry not yet shared");
        inner.grace = grace;
        Self {
            inner: Arc::new(inner),
        }
    }

    /// Serve `mounts` from now on. A mount whose definition is unchanged
    /// keeps its driver and what it answered; one that changed or is gone
    /// has its driver stopped and its answers forgotten.
    pub fn configure(&self, mounts: &[Mount]) {
        let stopped: Vec<Arc<Slot>> = {
            let mut slots = self.inner.slots.lock();
            let mut kept = HashMap::new();
            for mount in mounts {
                let slot = match slots.remove(&mount.id) {
                    Some(slot) if slot.mount == *mount => slot,
                    previous => {
                        if let Some(previous) = previous {
                            slots.insert(mount.id.clone(), previous);
                        }
                        Arc::new(Slot {
                            mount: mount.clone(),
                            starting: Mutex::new(()),
                            status: Mutex::new(Status::Idle),
                            attempts: AtomicU64::new(0),
                            stops: AtomicU64::new(0),
                            connecting: Mutex::new(None),
                        })
                    }
                };
                kept.insert(mount.id.clone(), slot);
            }
            let stopped = std::mem::replace(&mut *slots, kept);
            stopped.into_values().collect()
        };
        for slot in stopped {
            stop(&slot, self.inner.grace);
            self.inner.cache.lock().forget_mount(&slot.mount.id);
            let _ = self.inner.changed.send(SourceChange {
                mount: slot.mount.id.clone(),
                keys: Vec::new(),
            });
        }
    }

    /// Stop every driver: tell it the session is over and close its input.
    ///
    /// Waits until each driver has exited or been killed — a moment past
    /// the grace at most, since they are all given it at once — because this
    /// is what the app does as it quits, and a driver left to a thread of
    /// the quitting app would be left running.
    pub fn stop_all(&self) {
        let slots: Vec<Arc<Slot>> = self.inner.slots.lock().values().cloned().collect();
        let stopping: Vec<_> = slots
            .iter()
            .filter_map(|slot| stop(slot, self.inner.grace))
            .collect();
        for stopped in stopping {
            let _ = stopped.join();
        }
    }

    /// Told whenever a driver says something it answered may be out of
    /// date, or a mount was stopped.
    pub fn subscribe(&self) -> broadcast::Receiver<SourceChange> {
        self.inner.changed.subscribe()
    }

    /// Told whenever a title is learned that the store did not hold.
    pub fn subscribe_titles(&self) -> broadcast::Receiver<()> {
        self.inner.titles.subscribe()
    }

    /// How far `mount`'s driver has come, without asking it anything.
    pub fn status(&self, mount: &str) -> Option<MountStatus> {
        let slot = self.slot(mount)?;
        let status = slot.status.lock();
        Some(match &*status {
            Status::Idle => MountStatus::Idle,
            Status::Starting => MountStatus::Starting,
            Status::Ready { root, .. } => MountStatus::Ready(root.clone()),
            Status::Failed(failure) => MountStatus::Failed(failure.clone()),
        })
    }

    /// The top of `mount`'s source, starting its driver if it is not
    /// running. A driver that failed to start is tried again.
    pub fn root(&self, mount: &str) -> Result<Entry, Failure> {
        self.session(mount).map(|(_, root, _)| root)
    }

    /// Drop the current session and answers after credentials change.
    pub fn restart(&self, mount: &str) {
        if let Some(slot) = self.slot(mount) {
            if let Some(stopped) = stop(&slot, self.inner.grace) {
                let _ = stopped.join();
            }
            self.inner.cache.lock().forget_mount(mount);
            let _ = self.inner.changed.send(SourceChange {
                mount: mount.to_string(),
                keys: Vec::new(),
            });
        }
    }

    /// Let a driver that failed to start be started again on the next ask:
    /// the reader asked to try again.
    pub fn forget_failure(&self, mount: &str) {
        if let Some(slot) = self.slot(mount) {
            let mut status = slot.status.lock();
            if matches!(&*status, Status::Failed(_)) {
                *status = Status::Idle;
            }
        }
    }

    /// What `mount`'s driver said it can do, once it has started.
    pub fn capabilities(&self, mount: &str) -> Option<Capabilities> {
        match &*self.slot(mount)?.status.lock() {
            Status::Ready { capabilities, .. } => Some(*capabilities),
            Status::Idle | Status::Starting | Status::Failed(_) => None,
        }
    }

    /// Which session `mount` is answering in, if it is.
    #[cfg(test)]
    pub fn session_id(&self, mount: &str) -> Option<u64> {
        match &*self.slot(mount)?.status.lock() {
            Status::Ready { session, .. } => Some(*session),
            Status::Idle | Status::Starting | Status::Failed(_) => None,
        }
    }

    /// Mark `mount` failed and shut its session down — when `session` is
    /// still the one it is answering in. A session that has since been
    /// replaced is the only one the failure is about.
    pub(crate) fn fail_session(&self, mount: &str, session: u64, failure: Failure) {
        let Some(slot) = self.slot(mount) else {
            return;
        };
        let previous = {
            let mut status = slot.status.lock();
            match &*status {
                Status::Ready {
                    session: current, ..
                } if *current == session => {
                    Some(std::mem::replace(&mut *status, Status::Failed(failure)))
                }
                Status::Ready { .. } | Status::Idle | Status::Starting | Status::Failed(_) => None,
            }
        };
        // What is left of the session goes the way a stopped one does, so a
        // driver that keeps falling over leaves no process behind.
        if let Some(Status::Ready {
            client, process, ..
        }) = previous
        {
            shut_down(&client, process, self.inner.grace);
            // Whatever the source said changed while no session was open to
            // hear it was missed, so anything held of the mount may be out
            // of date. Its titles stay: they are names, not text.
            self.inner.change(mount, Vec::new());
        }
    }

    pub fn children(&self, at: &RemoteLocation) -> Result<Vec<Entry>, Failure> {
        if let Some(children) = self.cached_children(at) {
            return Ok(children);
        }
        let asked = self.inner.cache.lock().stamp(at);
        let listed = self.ask(&at.mount, |client| client.children(&at.key));
        let mut cache = self.inner.cache.lock();
        let entries = match listed {
            Ok(entries) => entries,
            Err(failure) => {
                if cache.stamp(at) == asked {
                    cache.failed.insert(at.clone(), failure.clone());
                }
                return Err(failure);
            }
        };
        // What was listed here before and is not now has moved, or gone:
        // left linked, it would be in two places, which may hold each other.
        cache.parents.retain(|child, parent| {
            parent != at || entries.iter().any(|entry| entry.key == child.key)
        });
        for entry in &entries {
            let child = RemoteLocation::new(&at.mount, &entry.key);
            cache.parents.insert(child, at.clone());
        }
        if cache.stamp(at) == asked {
            cache.failed.remove(at);
            cache.children.insert(at.clone(), entries.clone());
        }
        drop(cache);
        self.learn(&at.mount, &entries);
        Ok(entries)
    }

    pub fn read(&self, at: &RemoteLocation) -> Result<ReadResult, Failure> {
        if let Some(document) = self.inner.cache.lock().documents.get(at).cloned() {
            return Ok(document);
        }
        let asked = self.inner.cache.lock().stamp(at);
        let document = self.ask(&at.mount, |client| client.read(&at.key))?;
        {
            let mut cache = self.inner.cache.lock();
            if cache.stamp(at) == asked {
                cache.documents.insert(at.clone(), document.clone());
            }
            let known = cache.known.entry(at.clone()).or_default();
            known.title = Some(document.title.clone());
            if document.url.is_some() {
                known.url = document.url.clone();
            }
        }
        self.remember_titles([(Location::Remote(at.clone()), document.title.clone())]);
        Ok(document)
    }

    /// Where the link `target`, written in the document `from`, leads:
    /// another document of the same source, or nowhere.
    pub fn resolve(
        &self,
        from: &RemoteLocation,
        target: &str,
    ) -> Result<Option<Location>, Failure> {
        let key = self.ask(&from.mount, |client| client.resolve(&from.key, target))?;
        Ok(key.map(|key| Location::Remote(RemoteLocation::new(&from.mount, key))))
    }

    /// The file the document `from` names as `target`.
    pub fn fetch(&self, from: &RemoteLocation, target: &str) -> Result<Fetched, Failure> {
        self.ask(&from.mount, |client| client.fetch(&from.key, target))
    }

    /// The documents of `mount` that `query` names, best first.
    pub fn search(&self, mount: &str, query: &str, limit: u32) -> Result<Vec<Entry>, Failure> {
        let entries = self.ask(mount, |client| client.search(query, limit))?;
        self.learn(mount, &entries);
        Ok(entries)
    }

    /// What is held of the entries under `at`, without asking.
    pub fn listed(&self, at: &RemoteLocation) -> Listed {
        let cache = self.inner.cache.lock();
        if let Some(entries) = cache.children.get(at) {
            return Listed::Ready(entries.clone());
        }
        match cache.failed.get(at) {
            Some(failure) => Listed::Failed(failure.clone()),
            None => Listed::Unknown,
        }
    }

    /// What the text held for `at` is, as a tag that changes whenever what
    /// is held is dropped, and its length; `None` while none is held.
    pub fn revision(&self, at: &RemoteLocation) -> Option<(String, u64)> {
        let cache = self.inner.cache.lock();
        let document = cache.documents.get(at)?;
        Some((format!("{:?}", cache.stamp(at)), document.text.len() as u64))
    }

    /// Drop the text kept for `at`, so the next read asks its driver.
    pub fn forget_document(&self, at: &RemoteLocation) {
        let mut cache = self.inner.cache.lock();
        cache.documents.remove(at);
        cache.drop_key(at);
    }

    /// Drop every listing kept for `mount`, so the tree asks its driver
    /// again: for a source whose driver does not say when it changed.
    pub fn forget_listings(&self, mount: &str) {
        self.inner.cache.lock().forget_listings(mount);
    }

    /// The entries under `at` as last listed, if they still hold.
    pub fn cached_children(&self, at: &RemoteLocation) -> Option<Vec<Entry>> {
        self.inner.cache.lock().children.get(at).cloned()
    }

    /// The key whose listing `at` was last seen in.
    pub fn parent(&self, at: &RemoteLocation) -> Option<RemoteLocation> {
        self.inner.cache.lock().parents.get(at).cloned()
    }

    /// Where the source shows `at` in a browser, as far as an answer has
    /// said.
    pub fn url(&self, at: &RemoteLocation) -> Option<String> {
        self.inner
            .cache
            .lock()
            .known
            .get(at)
            .and_then(|known| known.url.clone())
    }

    /// What `at` is, as far as an answer has said.
    pub fn kind(&self, at: &RemoteLocation) -> Option<EntryKind> {
        self.inner
            .cache
            .lock()
            .known
            .get(at)
            .and_then(|known| known.kind)
    }

    /// The title a driver gave `at`, in this session or an earlier one.
    pub fn title(&self, at: &RemoteLocation) -> Option<String> {
        let known = self
            .inner
            .cache
            .lock()
            .known
            .get(at)
            .and_then(|known| known.title.clone());
        known.or_else(|| {
            self.inner
                .titles
                .read()
                .get(&Location::Remote(at.clone()))
                .cloned()
        })
    }

    fn slot(&self, mount: &str) -> Option<Arc<Slot>> {
        self.inner.slots.lock().get(mount).cloned()
    }

    /// Ask `mount`'s driver, starting it first if need be. A driver found
    /// gone is marked failed, so that the next request starts it again.
    fn ask<T>(
        &self,
        mount: &str,
        request: impl FnOnce(&Client) -> Result<T, ClientError>,
    ) -> Result<T, Failure> {
        let (client, _, session) = self.session(mount)?;
        request(&client).map_err(|error| {
            let failure = Failure::from(&error);
            if error == ClientError::Disconnected {
                self.fail_session(mount, session, failure.clone());
            }
            failure
        })
    }

    fn session(&self, mount: &str) -> Result<(Client, Entry, u64), Failure> {
        let slot = self.slot(mount).ok_or(Failure::Unknown)?;
        let seen = slot.attempts.load(Ordering::SeqCst);
        let _starting = slot.starting.lock();
        match &*slot.status.lock() {
            Status::Ready {
                client,
                root,
                session,
                ..
            } => return Ok((client.clone(), root.clone(), *session)),
            // Another request tried while this one waited; its answer is
            // this one's too, rather than a second driver started at once.
            Status::Failed(failure) if slot.attempts.load(Ordering::SeqCst) != seen => {
                return Err(failure.clone());
            }
            _ => {}
        }
        let stops = {
            let mut status = slot.status.lock();
            *status = Status::Starting;
            slot.stops.load(Ordering::SeqCst)
        };
        let started = self.start(&slot, stops);
        slot.attempts.fetch_add(1, Ordering::SeqCst);
        let session = self.inner.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        let mut status = slot.status.lock();
        // Stopped while it started — the mount taken out of the
        // configuration, or the app quitting: nothing is left to keep it.
        if slot.stops.load(Ordering::SeqCst) != stops {
            drop(status);
            if let Ok((client, _, _, process)) = started {
                shut_down(&client, process, self.inner.grace);
            }
            return Err(Failure::Unknown);
        }
        match started {
            Ok((client, root, capabilities, process)) => {
                *status = Status::Ready {
                    session,
                    client: client.clone(),
                    root: root.clone(),
                    capabilities,
                    process,
                };
                drop(status);
                self.learn(mount, std::slice::from_ref(&root));
                Ok((client, root, session))
            }
            Err(failure) => {
                tracing::info!(mount, %failure, "The driver did not start");
                *status = Status::Failed(failure.clone());
                Err(failure)
            }
        }
    }

    fn start(&self, slot: &Slot, stops: u64) -> Result<Started, Failure> {
        let on_changed: OnChanged = {
            let inner = Arc::downgrade(&self.inner);
            let mount = slot.mount.id.clone();
            Box::new(move |params: ChangedParams| changed(&inner, &mount, params.keys))
        };
        let Connection {
            client,
            settings,
            process,
        } = self.inner.connector.connect(&slot.mount, on_changed)?;
        {
            let status = slot.status.lock();
            if slot.stops.load(Ordering::SeqCst) != stops {
                drop(status);
                shut_down(&client, process, self.inner.grace);
                return Err(Failure::Unknown);
            }
            *slot.connecting.lock() = Some((client.clone(), process));
        }
        let initialized = client.initialize(settings);
        let connecting = {
            let _status = slot.status.lock();
            slot.connecting.lock().take()
        };
        // Gone: the slot was stopped meanwhile, which shut the driver down.
        let Some((_, process)) = connecting else {
            return Err(Failure::Unknown);
        };
        match initialized {
            Ok(initialized) => Ok((client, initialized.root, initialized.capabilities, process)),
            Err(error) => {
                shut_down(&client, process, self.inner.grace);
                Err(Failure::from(&error))
            }
        }
    }

    /// Keep what `entries` say about their keys.
    fn learn(&self, mount: &str, entries: &[Entry]) {
        {
            let mut cache = self.inner.cache.lock();
            for entry in entries {
                let known = cache
                    .known
                    .entry(RemoteLocation::new(mount, &entry.key))
                    .or_default();
                known.title = Some(entry.title.clone());
                known.kind = Some(entry.kind);
                known.url = entry.url.clone();
            }
        }
        self.remember_titles(entries.iter().map(|entry| {
            (
                Location::Remote(RemoteLocation::new(mount, &entry.key)),
                entry.title.clone(),
            )
        }));
    }

    /// Keep titles past this session, so the history and the stars can
    /// name a document before its driver is asked again.
    fn remember_titles(&self, titles: impl IntoIterator<Item = (Location, String)>) {
        let titles: Vec<_> = titles.into_iter().collect();
        self.inner.titles.update(|kept| {
            let mut changed = false;
            for (location, title) in titles {
                if kept.get(&location) != Some(&title) {
                    kept.insert(location, title);
                    changed = true;
                }
            }
            ((), changed)
        });
    }
}

/// A driver said `keys` of `mount` may be out of date.
fn changed(inner: &Weak<Inner>, mount: &str, keys: Vec<String>) {
    if let Some(inner) = inner.upgrade() {
        inner.change(mount, keys);
    }
}

impl Inner {
    /// Drop what is held of `keys` of `mount` — all of it, with none — and
    /// tell those who show it.
    fn change(&self, mount: &str, keys: Vec<String>) {
        let change = SourceChange {
            mount: mount.to_string(),
            keys,
        };
        self.cache.lock().forget(&change);
        tracing::debug!(?change, "A source changed");
        let _ = self.changed.send(change);
    }
}

fn stop(slot: &Slot, grace: Duration) -> Option<JoinHandle<()>> {
    let (previous, connecting) = {
        let mut status = slot.status.lock();
        slot.stops.fetch_add(1, Ordering::SeqCst);
        (
            std::mem::replace(&mut *status, Status::Idle),
            slot.connecting.lock().take(),
        )
    };
    match previous {
        Status::Ready {
            client, process, ..
        } => shut_down(&client, process, grace),
        Status::Starting => {
            let (client, process) = connecting?;
            shut_down(&client, process, grace)
        }
        Status::Idle | Status::Failed(_) => None,
    }
}

/// End a session: tell the driver, and close its input. Its process, off
/// the caller's thread, is given `grace` to exit, then killed — a driver
/// hung in a request hears neither — and reaped either way, so it does not
/// linger as a zombie.
fn shut_down(
    client: &Client,
    process: Option<Box<dyn DriverProcess>>,
    grace: Duration,
) -> Option<JoinHandle<()>> {
    client.exit();
    let mut process = process?;
    Some(std::thread::spawn(move || {
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if process.has_exited() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if process.has_exited() {
            return;
        }
        process.kill();
        process.wait();
    }))
}
