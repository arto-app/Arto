use super::{Failure, SourceChange, Titles};
use crate::config::Mount;
use crate::utils::data_store::Shared;
use arto_driver::{ChangedParams, Client, ClientError, Entry, EntryKind, ReadResult};
use arto_types::{Location, RemoteLocation};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// What a driver's change notices are handed to.
pub type OnChanged = Box<dyn Fn(ChangedParams) + Send + 'static>;

/// A session with a driver that has been started but not yet initialized,
/// and the process it runs in, when there is one.
pub struct Connection {
    pub client: Client,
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
/// source, and its process.
type Started = (Client, Entry, Option<Box<dyn DriverProcess>>);

/// How long a driver told the session is over is given to exit before it
/// is killed.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// Starts a mount's driver.
pub trait Connector: Send + Sync + 'static {
    /// Start the driver `mount` names, handing what it says changed to
    /// `on_changed`. The error is why it could not be started.
    fn connect(&self, mount: &Mount, on_changed: OnChanged) -> Result<Connection, String>;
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
        process: Option<Box<dyn DriverProcess>>,
    },
    Failed(Failure),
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
    /// How many times the slot was stopped. A start that finds it moved
    /// was stopped while it ran, and its session is shut down, not kept.
    stops: AtomicU64,
}

/// What is known about a key, from whatever answer last named it.
#[derive(Debug, Clone, Default)]
struct Known {
    title: Option<String>,
    url: Option<String>,
    kind: Option<EntryKind>,
}

#[derive(Default)]
struct Cache {
    children: HashMap<RemoteLocation, Vec<Entry>>,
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
            self.documents.retain(|at, _| at.mount != change.mount);
            self.drop_mount(&change.mount);
            return;
        }
        for key in &change.keys {
            let at = RemoteLocation::new(&change.mount, key);
            self.children.remove(&at);
            self.documents.remove(&at);
            self.drop_key(&at);
        }
    }

    fn forget_listings(&mut self, mount: &str) {
        self.children.retain(|at, _| at.mount != mount);
        self.drop_mount(mount);
    }

    fn forget_mount(&mut self, mount: &str) {
        self.drop_mount(mount);
        self.children.retain(|at, _| at.mount != mount);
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
pub struct Registry {
    inner: Arc<Inner>,
}

impl Registry {
    pub fn new(connector: impl Connector, titles: Shared<Titles>) -> Self {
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
    pub fn stop_all(&self) {
        let slots: Vec<Arc<Slot>> = self.inner.slots.lock().values().cloned().collect();
        for slot in slots {
            stop(&slot, self.inner.grace);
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
        }
    }

    pub fn children(&self, at: &RemoteLocation) -> Result<Vec<Entry>, Failure> {
        if let Some(children) = self.cached_children(at) {
            return Ok(children);
        }
        let asked = self.inner.cache.lock().stamp(at);
        let entries = self.ask(&at.mount, |client| client.children(&at.key))?;
        let mut cache = self.inner.cache.lock();
        for entry in &entries {
            let child = RemoteLocation::new(&at.mount, &entry.key);
            cache.parents.insert(child, at.clone());
        }
        if cache.stamp(at) == asked {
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
            known.url = document.url.clone();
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

    /// The keys above `at`, from the one whose listing it was seen in up
    /// to the top of the source, as far as listings have shown them.
    pub fn ancestors(&self, at: &RemoteLocation) -> Vec<RemoteLocation> {
        let cache = self.inner.cache.lock();
        let mut ancestors: Vec<RemoteLocation> = Vec::new();
        let mut current = at;
        while let Some(parent) = cache.parents.get(current) {
            // A source whose keys list each other would otherwise go round
            // for good.
            if parent == at || ancestors.contains(parent) {
                break;
            }
            ancestors.push(parent.clone());
            current = parent;
        }
        ancestors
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

    /// The title a driver gave `location`, in this session or an earlier
    /// one. A file has none.
    pub fn title(&self, location: &Location) -> Option<String> {
        let Location::Remote(at) = location else {
            return None;
        };
        let known = self
            .inner
            .cache
            .lock()
            .known
            .get(at)
            .and_then(|known| known.title.clone());
        known.or_else(|| self.inner.titles.read().get(location).cloned())
    }

    /// Where the source itself shows `location`, if its driver said.
    pub fn url(&self, location: &Location) -> Option<String> {
        let Location::Remote(at) = location else {
            return None;
        };
        self.inner
            .cache
            .lock()
            .known
            .get(at)
            .and_then(|known| known.url.clone())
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
        let started = self.start(&slot);
        slot.attempts.fetch_add(1, Ordering::SeqCst);
        let session = self.inner.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        let mut status = slot.status.lock();
        // Stopped while it started — the mount taken out of the
        // configuration, or the app quitting: nothing is left to keep it.
        if slot.stops.load(Ordering::SeqCst) != stops {
            drop(status);
            if let Ok((client, _, process)) = started {
                shut_down(&client, process, self.inner.grace);
            }
            return Err(Failure::Unknown);
        }
        match started {
            Ok((client, root, process)) => {
                *status = Status::Ready {
                    session,
                    client: client.clone(),
                    root: root.clone(),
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

    fn start(&self, slot: &Slot) -> Result<Started, Failure> {
        let on_changed: OnChanged = {
            let inner = Arc::downgrade(&self.inner);
            let mount = slot.mount.id.clone();
            Box::new(move |params: ChangedParams| changed(&inner, &mount, params.keys))
        };
        let Connection { client, process } = self
            .inner
            .connector
            .connect(&slot.mount, on_changed)
            .map_err(Failure::NotStarted)?;
        match client.initialize(slot.mount.settings.clone()) {
            Ok(initialized) => Ok((client, initialized.root, process)),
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
                known.url = entry.url.clone();
                known.kind = Some(entry.kind);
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
    let Some(inner) = inner.upgrade() else {
        return;
    };
    let change = SourceChange {
        mount: mount.to_string(),
        keys,
    };
    inner.cache.lock().forget(&change);
    tracing::debug!(?change, "A source changed");
    let _ = inner.changed.send(change);
}

fn stop(slot: &Slot, grace: Duration) {
    let previous = {
        let mut status = slot.status.lock();
        slot.stops.fetch_add(1, Ordering::SeqCst);
        std::mem::replace(&mut *status, Status::Idle)
    };
    if let Status::Ready {
        client, process, ..
    } = previous
    {
        shut_down(&client, process, grace);
    }
}

/// End a session: tell the driver, and close its input. Its process, off
/// the caller's thread, is given `grace` to exit, then killed — a driver
/// hung in a request hears neither — and reaped either way, so it does not
/// linger as a zombie.
fn shut_down(client: &Client, process: Option<Box<dyn DriverProcess>>, grace: Duration) {
    client.exit();
    let Some(mut process) = process else {
        return;
    };
    std::thread::spawn(move || {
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
    });
}
