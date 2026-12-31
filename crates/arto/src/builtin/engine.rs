//! The engine extension that runs the models of the Built-in lenses: one
//! process shared by every window, started when a lens needs it and stopped
//! once it has been idle for a while.
//!
//! A GPU that fails is not asked again: the engine is started over on the
//! processor and the request tried once more, and every request after it
//! runs there until Arto is started again.

use super::{Ability, Error, Task};
use arto_config::{BuiltinDevice, TranslationDirection, TranslationLanguage, TranslationSource};
use arto_engine::{
    Answer, Capabilities, ChatParams, Client, ClientError, Device, Direction, InitializeResult,
    Language, ProgressParams, Source, Switch, TranslateParams, CPU_UNSUPPORTED, DEVICE_UNAVAILABLE,
    INFERENCE_FAILED, INVALID_OUTPUT,
};
use arto_extension::{Installed, Kind, Store};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};

/// How long an engine may take to answer `initialize`: a first start
/// compiles its shaders, which a slow machine takes a while over.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the engine is kept after its last request.
const IDLE: Duration = Duration::from_secs(300);
/// How long an engine told to exit is given before it is killed.
const GRACE: Duration = Duration::from_secs(3);
/// How often the idle engine is looked at.
const IDLE_CHECK: Duration = Duration::from_secs(15);
const TIMED_OUT: &str = "The request timed out";

/// What Arto learned of an engine right after installing it, kept with the
/// installed version by the extension store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Probe {
    /// The engine started and said what it offers.
    Ready(InitializeResult),
    /// The engine refused to start, with its own code and reason: on
    /// [`CPU_UNSUPPORTED`], this processor is below what it needs.
    Refused { code: i64, message: String },
}

impl Probe {
    /// What the store recorded for `installed`, if anything was.
    pub(crate) fn of(installed: &Installed) -> Option<Self> {
        serde_json::from_value(installed.notes.clone()).ok()
    }

    /// Why this computer cannot run the engine, when the probe said so.
    pub(crate) fn unsupported(&self) -> Option<&str> {
        match self {
            Self::Refused { code, message } if *code == CPU_UNSUPPORTED => Some(message),
            _ => None,
        }
    }
}

/// The engine extension the Built-in lenses run on: the first by name
/// among those installed.
pub(crate) fn installed_in(store: &Store) -> Option<Installed> {
    first_engine(&store.installed()).cloned()
}

/// The engine among `installed` the Built-in lenses run on: the first by
/// name.
pub(crate) fn first_engine(installed: &[Installed]) -> Option<&Installed> {
    installed
        .iter()
        .filter(|extension| extension.manifest.kind == Kind::Engine)
        .min_by(|a, b| a.manifest.name.cmp(&b.manifest.name))
}

/// How many blocks a page hands over for translation before the first of
/// them is answered: as many waiting as the engine translates at once, so
/// that it has the next text at hand while the page shows the last one.
pub(crate) fn in_flight(capabilities: Option<&Capabilities>) -> usize {
    let at_once = capabilities.map_or(1, |capabilities| capabilities.concurrency.max(1)) as usize;
    at_once * 2
}

struct Session {
    manager: &'static Manager,
    /// Tells this engine from the ones started before and after it, and
    /// finds its process among those the manager sees out.
    generation: u64,
    client: Client,
    device: Device,
    /// The program it runs: a path that names the extension and the build.
    executable: PathBuf,
    capabilities: Capabilities,
    room: Arc<Semaphore>,
}

impl Session {
    /// The process, taken by whoever sees it out.
    fn take_process(&self) -> Option<Child> {
        self.manager
            .processes
            .lock()
            .remove(&self.generation)
            .map(|starting| starting.process)
    }

    async fn stop(self) {
        stop(self.client.clone(), self.take_process()).await;
    }
}

impl Drop for Session {
    /// A session dropped before it was stopped, as when the request that
    /// was starting the engine is cancelled, still sees its process out.
    fn drop(&mut self) {
        if let Some(process) = self.take_process() {
            self.client.exit();
            std::thread::spawn(move || wait_or_kill(process));
        }
    }
}

pub(crate) struct Manager {
    store: &'static Store,
    device: fn() -> BuiltinDevice,
    session: Mutex<Option<Session>>,
    /// Set once the GPU failed: the processor from then on.
    cpu_only: AtomicBool,
    in_flight: AtomicUsize,
    generations: AtomicU64,
    /// Every engine process started and not yet seen out, by generation,
    /// with the client that tells it to exit: reachable while the session
    /// that starts it is still being set up.
    processes: parking_lot::Mutex<HashMap<u64, Starting>>,
    /// The engines Arto ended itself, by generation: a request they cut
    /// off was not failed by the GPU.
    retired: parking_lot::Mutex<HashSet<u64>>,
    last_used: parking_lot::Mutex<Instant>,
    watching: AtomicBool,
}

static MANAGER: LazyLock<Manager> = LazyLock::new(|| {
    Manager::new(crate::extensions::store(), || {
        crate::config::CONFIG.read().builtin.device
    })
});

pub(crate) fn manager() -> &'static Manager {
    &MANAGER
}

impl Manager {
    fn new(store: &'static Store, device: fn() -> BuiltinDevice) -> Self {
        Self {
            store,
            device,
            session: Mutex::new(None),
            cpu_only: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
            generations: AtomicU64::new(0),
            processes: parking_lot::Mutex::new(HashMap::new()),
            retired: parking_lot::Mutex::new(HashSet::new()),
            last_used: parking_lot::Mutex::new(Instant::now()),
            watching: AtomicBool::new(false),
        }
    }

    /// The engine extension, if one is installed.
    pub(crate) fn installed(&self) -> Option<Installed> {
        installed_in(self.store)
    }

    /// How many translations a page keeps in flight: by the running engine,
    /// or else by what the installed one said when it was probed.
    pub(crate) fn in_flight(&self) -> usize {
        let live = self
            .session
            .try_lock()
            .ok()
            .and_then(|session| session.as_ref().map(|session| session.capabilities.clone()));
        let probed = || match self.installed().and_then(|installed| Probe::of(&installed)) {
            Some(Probe::Ready(result)) => Some(result.capabilities),
            _ => None,
        };
        in_flight(live.or_else(probed).as_ref())
    }

    /// Have the engine run `task` over `texts` with the model at `model`,
    /// one text per request, as many at once as it allows. `timeout` bounds
    /// the whole: starting the engine, waiting for a turn, and the answers.
    pub(crate) async fn complete(
        &'static self,
        model: &Path,
        task: Task,
        texts: Vec<String>,
        timeout: Duration,
    ) -> Result<Vec<String>, Error> {
        let _busy = Busy::begin(self);
        let deadline = Instant::now() + timeout;
        let reached = Arc::new(Reached::default());
        match tokio::time::timeout(
            timeout,
            self.complete_on(model, &task, texts, deadline, &reached),
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(_) => {
                // An engine holding a text of this request past the deadline
                // may be stuck, and the next request gets a fresh one. A
                // request that only waited for its turn says nothing about
                // the engine, which is answering someone else.
                if let Some(generation) = reached.stuck_on() {
                    self.forget(generation).await;
                }
                Err(Error::Runtime(TIMED_OUT.to_string()))
            }
        }
    }

    async fn complete_on(
        &'static self,
        model: &Path,
        task: &Task,
        texts: Vec<String>,
        deadline: Instant,
        reached: &Arc<Reached>,
    ) -> Result<Vec<String>, Error> {
        let mut retried = false;
        let mut results: Vec<Option<Result<String, Error>>> = vec![None; texts.len()];
        let mut pending: Vec<usize> = (0..texts.len()).collect();
        loop {
            // Looked up again on a retry: the engine may have been replaced
            // meanwhile, and the program the request started on removed.
            let installed = self.installed().ok_or(Error::NoEngine)?;
            let (generation, device, client, room, capabilities) =
                match self.session_for(&installed).await {
                    Ok(session) => session,
                    Err(NoSession::Replaced) => continue,
                    Err(NoSession::Failed(error)) => return Err(error),
                };
            reached.moved_to(generation);
            let ability = task.ability();
            if !offers(&capabilities, ability) {
                return Err(Error::EngineLacks(ability));
            }
            let mut answers = tokio::task::JoinSet::new();
            for index in pending.drain(..) {
                let text = texts[index].clone();
                let client = client.clone();
                let room = room.clone();
                let task = task.clone();
                let model = model.to_string_lossy().into_owned();
                let reached = reached.clone();
                answers.spawn(async move {
                    let _permit = room.acquire_owned().await;
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return (
                            index,
                            text,
                            Err(Fault::Request(Error::Runtime(TIMED_OUT.to_string()))),
                        );
                    }
                    reached.asking.fetch_add(1, Ordering::AcqRel);
                    let answer = ask(&client, &model, &task, text.clone(), left).await;
                    reached.asking.fetch_sub(1, Ordering::AcqRel);
                    (index, text, answer)
                });
            }
            let mut failed_by_gpu = Vec::new();
            let mut hung = false;
            while let Some(joined) = answers.join_next().await {
                let Ok((index, text, answer)) = joined else {
                    continue;
                };
                results[index] = Some(match answer {
                    Ok(answer) => Ok(answer),
                    Err(Fault::Gpu(reason)) => {
                        failed_by_gpu.push(index);
                        if !retried && device != Device::Cpu {
                            // The rest of the batch would wait on the same
                            // GPU, perhaps until the deadline; it is run
                            // again on the processor instead.
                            answers.shutdown().await;
                        }
                        Err(Error::Runtime(reason))
                    }
                    Err(Fault::Hung) => {
                        hung = true;
                        Err(Error::Runtime(TIMED_OUT.to_string()))
                    }
                    Err(Fault::Text(error)) => match task {
                        // A translation that failed leaves its original in
                        // place; the rest of the page is still translated.
                        Task::Translate(_) if error == Error::InvalidOutput => Ok(text),
                        _ => Err(error),
                    },
                    Err(Fault::Request(error)) => Err(error),
                });
            }
            if !failed_by_gpu.is_empty() {
                let again = match self.judge(generation, device).await {
                    Blame::Nobody => true,
                    Blame::Gpu if !retried => {
                        self.fall_back_to_cpu().await;
                        retried = true;
                        true
                    }
                    Blame::Gpu | Blame::Processor => false,
                };
                if again {
                    pending = (0..texts.len())
                        .filter(|index| results[*index].is_none() || failed_by_gpu.contains(index))
                        .collect();
                    continue;
                }
            }
            if hung {
                self.forget(generation).await;
            }
            return results
                .into_iter()
                .map(|result| result.unwrap_or(Err(Error::InvalidOutput)))
                .collect();
        }
    }

    /// Who is to blame for a device failure a request met on the engine of
    /// `failed`, which ran on `device`.
    async fn judge(&'static self, failed: u64, device: Device) -> Blame {
        if self.retired.lock().contains(&failed) {
            // Arto ended that engine itself, cutting the request off; the
            // one running now is not to blame, whatever device either is on.
            Blame::Nobody
        } else if device == Device::Cpu {
            Blame::Processor
        } else {
            Blame::Gpu
        }
    }

    /// Give up on the GPU: run every request from now on the processor,
    /// stopping whichever engine runs on the GPU now.
    async fn fall_back_to_cpu(&'static self) {
        let mut session = self.session.lock().await;
        tracing::warn!("The engine failed on the GPU; starting it over on the processor");
        self.cpu_only.store(true, Ordering::Release);
        if session
            .as_ref()
            .is_some_and(|current| current.device != Device::Cpu)
        {
            if let Some(stopped) = session.take() {
                self.retire(stopped).await;
            }
        }
    }

    /// Stop the engine of `generation` when it is still the one running:
    /// it did not answer in time, and the next request starts a fresh one.
    async fn forget(&'static self, generation: u64) {
        let mut session = self.session.lock().await;
        if session
            .as_ref()
            .is_some_and(|current| current.generation == generation)
        {
            tracing::warn!("The engine did not answer in time; it is stopped for the next request");
            if let Some(stopped) = session.take() {
                self.retire(stopped).await;
            }
        }
    }

    /// Whether another program than `executable`, or none, is the engine
    /// now.
    fn replaced(&self, executable: &Path) -> bool {
        self.installed()
            .is_none_or(|now| now.executable != executable)
    }

    /// Stop an engine Arto has no more use for, remembering that it was
    /// Arto who ended it.
    async fn retire(&self, session: Session) {
        self.retired.lock().insert(session.generation);
        session.stop().await;
    }

    /// The running engine's client, its room and what it offers, starting
    /// the engine when none runs, or when the one running is not the
    /// program or the device the settings and the installed extension ask
    /// for now.
    async fn session_for(
        &'static self,
        installed: &Installed,
    ) -> Result<(u64, Device, Client, Arc<Semaphore>, Capabilities), NoSession> {
        let mut session = self.session.lock().await;
        // Read under the lock: a fallback to the processor that lands while
        // this request waits for its turn must not be undone by it.
        let wanted = self.wanted_device();
        if let Some(current) = session.as_ref() {
            if !current.client.is_open() {
                // The engine ended on its own; a request it cut off still
                // has its failure to judge.
                if let Some(ended) = session.take() {
                    ended.stop().await;
                }
            } else if current.device != wanted || current.executable != installed.executable {
                if let Some(stopped) = session.take() {
                    self.retire(stopped).await;
                }
            }
        }
        if session.is_none() {
            let started = match self.start(installed, wanted).await {
                Ok((started, _)) => Ok(started),
                Err(failure)
                    if failure.gpu_suspect
                        && wanted != Device::Cpu
                        && !self.replaced(&installed.executable) =>
                {
                    tracing::warn!(
                        reason = %failure.error,
                        "The engine failed to start on the GPU; starting it on the processor"
                    );
                    self.cpu_only.store(true, Ordering::Release);
                    self.start(installed, Device::Cpu)
                        .await
                        .map(|(started, _)| started)
                        .map_err(|failure| failure.error)
                }
                Err(failure) => Err(failure.error),
            };
            let started = match started {
                Ok(started) => started,
                // An update took the program away under the start, or ended
                // it: neither the engine nor the device is to blame.
                Err(_) if self.replaced(&installed.executable) => return Err(NoSession::Replaced),
                Err(error) => return Err(NoSession::Failed(error)),
            };
            *session = Some(started);
            self.watch_idle();
        }
        let current = session.as_ref().expect("a session was just started");
        Ok((
            current.generation,
            current.device,
            current.client.clone(),
            current.room.clone(),
            current.capabilities.clone(),
        ))
    }

    fn wanted_device(&self) -> Device {
        if self.cpu_only.load(Ordering::Acquire) {
            return Device::Cpu;
        }
        match (self.device)() {
            BuiltinDevice::Auto => Device::Auto,
            BuiltinDevice::Cpu => Device::Cpu,
        }
    }

    async fn start(
        &'static self,
        installed: &Installed,
        device: Device,
    ) -> Result<(Session, InitializeResult), StartFailure> {
        let (client, process) = launch(installed, |progress| {
            tracing::debug!(model = %progress.model, loaded = progress.loaded, "The engine is loading a model");
        })
        .map_err(|error| StartFailure {
            error,
            gpu_suspect: false,
        })?;
        // The process is on the manager's books from here on, so that a
        // start cut short, by the request or by Arto quitting, still ends it.
        let generation = self.generations.fetch_add(1, Ordering::AcqRel);
        self.processes.lock().insert(
            generation,
            Starting {
                client: client.clone(),
                process,
                executable: installed.executable.clone(),
            },
        );
        let mut session = Session {
            manager: self,
            generation,
            client,
            device,
            executable: installed.executable.clone(),
            capabilities: Capabilities::default(),
            room: Arc::new(Semaphore::new(1)),
        };
        match session.client.initialize(device, START_TIMEOUT).await {
            Ok(result) => {
                session.capabilities = result.capabilities.clone();
                session.room = Arc::new(Semaphore::new(
                    result.capabilities.concurrency.max(1) as usize
                ));
                Ok((session, result))
            }
            Err(error) => {
                session.stop().await;
                let gpu_suspect = match &error {
                    ClientError::Disconnected => true,
                    ClientError::Refused(refused) => {
                        refused.code == DEVICE_UNAVAILABLE || refused.code == INFERENCE_FAILED
                    }
                    _ => false,
                };
                let error = match error {
                    ClientError::Refused(refused) if refused.code == CPU_UNSUPPORTED => {
                        Error::EngineUnsupported(refused.message)
                    }
                    other => Error::EngineUnavailable(other.to_string()),
                };
                Err(StartFailure { error, gpu_suspect })
            }
        }
    }

    /// Stop the engine once it has gone unused for [`IDLE`].
    fn watch_idle(&'static self) {
        if self.watching.swap(true, Ordering::AcqRel) {
            return;
        }
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(IDLE_CHECK).await;
                self.stop_if_idle().await;
            }
        });
    }

    /// Stop the engine when no request runs and none has for [`IDLE`],
    /// judged with the session held: a request starting meanwhile either
    /// counts as running or finds the engine gone and starts one.
    async fn stop_if_idle(&'static self) -> bool {
        let mut session = self.session.lock().await;
        let idle =
            self.in_flight.load(Ordering::Acquire) == 0 && self.last_used.lock().elapsed() >= IDLE;
        if !idle {
            return false;
        }
        if let Some(stopped) = session.take() {
            tracing::debug!("Stopping the idle engine");
            self.retire(stopped).await;
        }
        true
    }

    /// Start `installed` once to learn what it offers, or why it cannot
    /// run here, and keep that with it in the store.
    pub(crate) async fn probe(&'static self, installed: &Installed) -> Option<Probe> {
        if installed.manifest.kind != Kind::Engine {
            return None;
        }
        // The engines of the version replaced go first, one still starting
        // included, whose start would otherwise hold the session.
        self.stop_if_replaced().await;
        if let Some(stopped) = self.session.lock().await.take() {
            self.retire(stopped).await;
        }
        let device = self.wanted_device();
        let probe = match self.start(installed, device).await {
            Ok((session, result)) => {
                self.retire(session).await;
                Probe::Ready(result)
            }
            Err(StartFailure {
                error: Error::EngineUnsupported(message),
                ..
            }) => Probe::Refused {
                code: CPU_UNSUPPORTED,
                message,
            },
            Err(failure) => {
                tracing::warn!(error = %failure.error, "The engine could not be probed");
                return None;
            }
        };
        if let Err(error) = self.store.annotate(
            installed,
            serde_json::to_value(&probe).expect("a probe serializes"),
        ) {
            tracing::warn!(%error, "What the engine said could not be kept");
        }
        Some(probe)
    }

    /// Stop every engine Arto started, the one running and one still
    /// starting alike, waiting until each has exited or been killed: what
    /// the app does as it quits.
    pub(crate) fn stop_blocking(&self) {
        let starting: Vec<_> = self.processes.lock().drain().collect();
        for (
            _,
            Starting {
                client, process, ..
            },
        ) in starting
        {
            client.exit();
            wait_or_kill(process);
        }
    }

    /// Stop every engine, running or still starting, whose program is no
    /// longer the one installed, as after the reader removed the extension:
    /// a request under way on it goes on with what is installed now, or is
    /// told that there is no engine, and a probe of it comes to nothing.
    pub(crate) async fn stop_if_replaced(&'static self) {
        // The processes first: the session is held by whoever is starting
        // one, for as long as it takes to start, and ending the process
        // ends that wait.
        let replaced: Vec<(u64, Starting)> = {
            let mut processes = self.processes.lock();
            let generations: Vec<u64> = processes
                .iter()
                .filter(|(_, starting)| self.replaced(&starting.executable))
                .map(|(generation, _)| *generation)
                .collect();
            generations
                .iter()
                .filter_map(|generation| {
                    processes
                        .remove(generation)
                        .map(|starting| (*generation, starting))
                })
                .collect()
        };
        for (
            generation,
            Starting {
                client, process, ..
            },
        ) in replaced
        {
            // Retired before it is told to exit: a request it cuts off judges
            // its failure as soon as the engine is gone.
            self.retired.lock().insert(generation);
            stop(client, Some(process)).await;
        }
        let mut session = self.session.lock().await;
        if session
            .as_ref()
            .is_some_and(|current| self.replaced(&current.executable))
        {
            if let Some(stopped) = session.take() {
                self.retire(stopped).await;
            }
        }
    }
}

/// Who is to blame for a device failure a request met.
enum Blame {
    /// Arto itself ended the engine under the request; it runs again as
    /// it was.
    Nobody,
    /// The GPU; the request runs again on the processor.
    Gpu,
    /// The processor, which has nothing to fall back to.
    Processor,
}

/// An engine process Arto started and has not yet seen out.
struct Starting {
    client: Client,
    process: Child,
    executable: PathBuf,
}

/// A request under way: keeps the engine from being stopped as idle, and
/// marks when it was last used, however the request ends.
struct Busy(&'static Manager);

impl Busy {
    fn begin(manager: &'static Manager) -> Self {
        manager.in_flight.fetch_add(1, Ordering::AcqRel);
        Self(manager)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        *self.0.last_used.lock() = Instant::now();
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Why a request got no engine to run on.
enum NoSession {
    /// The engine was replaced while it started; the one installed now is
    /// the one to run on.
    Replaced,
    Failed(Error),
}

/// Why the engine did not start, and whether the GPU is to suspect: the
/// engine died, or said its device or inference failed.
struct StartFailure {
    error: Error,
    gpu_suspect: bool,
}

/// How far a request got, for its timeout to tell a stuck engine from a
/// busy one.
#[derive(Default)]
struct Reached {
    /// The engine the request ran on.
    generation: parking_lot::Mutex<Option<u64>>,
    /// Texts sent to the engine and not answered. A text cut short by the
    /// timeout stays counted: the engine was holding it.
    asking: AtomicUsize,
}

impl Reached {
    /// The request goes on with the engine of `generation`, which holds
    /// nothing of it yet: texts cut short on the engine before do not count
    /// against this one.
    fn moved_to(&self, generation: u64) {
        *self.generation.lock() = Some(generation);
        self.asking.store(0, Ordering::Release);
    }

    /// The engine that holds a text of this request, if one does.
    fn stuck_on(&self) -> Option<u64> {
        if self.asking.load(Ordering::Acquire) == 0 {
            return None;
        }
        *self.generation.lock()
    }
}

/// Why one text was not answered.
enum Fault {
    /// The GPU is suspect: the engine died under the request, or said its
    /// device or inference failed.
    Gpu(String),
    /// The engine did not answer in time.
    Hung,
    /// This text alone was not answered.
    Text(Error),
    /// The request as a whole failed, for a reason of its own.
    Request(Error),
}

fn offers(capabilities: &Capabilities, ability: Ability) -> bool {
    match ability {
        Ability::Translate => capabilities.translate,
        Ability::Chat => capabilities.chat,
    }
}

async fn ask(
    client: &Client,
    model: &str,
    task: &Task,
    text: String,
    timeout: Duration,
) -> Result<String, Fault> {
    let answers = match task {
        Task::Translate(direction) => {
            client
                .translate(
                    TranslateParams {
                        model: Some(model.to_string()),
                        direction: direction_of(direction),
                        texts: vec![text],
                    },
                    timeout,
                )
                .await
        }
        Task::Chat { system, .. } => {
            client
                .chat(
                    ChatParams {
                        model: Some(model.to_string()),
                        system: system.clone(),
                        context_length: Some(task.context()),
                        texts: vec![text],
                    },
                    timeout,
                )
                .await
        }
    };
    let answers = answers.map_err(|error| match error {
        ClientError::Disconnected => Fault::Gpu("the engine stopped".to_string()),
        ClientError::Refused(refused)
            if refused.code == DEVICE_UNAVAILABLE || refused.code == INFERENCE_FAILED =>
        {
            Fault::Gpu(refused.message)
        }
        ClientError::Refused(refused) if refused.code == INVALID_OUTPUT => {
            Fault::Text(Error::InvalidOutput)
        }
        ClientError::TimedOut => Fault::Hung,
        other => Fault::Request(Error::Runtime(other.to_string())),
    })?;
    let mut answers = answers.into_iter();
    match (answers.next(), answers.next()) {
        (Some(Answer::Text { text }), None) => Ok(text),
        (Some(Answer::Failed { error }), None) => Err(match error.code {
            INVALID_OUTPUT => Fault::Text(Error::InvalidOutput),
            DEVICE_UNAVAILABLE | INFERENCE_FAILED => Fault::Gpu(error.message),
            _ => Fault::Text(Error::Runtime(error.message)),
        }),
        _ => Err(Fault::Request(Error::InvalidOutput)),
    }
}

fn direction_of(direction: &TranslationDirection) -> Direction {
    match direction {
        TranslationDirection::Switch(arto_config::TranslationSwitch::JapaneseEnglish) => {
            Direction::Switch(Switch::JapaneseEnglish)
        }
        TranslationDirection::Fixed { from, to } => Direction::Fixed {
            from: match from {
                TranslationSource::Auto => Source::Auto,
                TranslationSource::En => Source::En,
                TranslationSource::Ja => Source::Ja,
            },
            to: match to {
                TranslationLanguage::En => Language::En,
                TranslationLanguage::Ja => Language::Ja,
            },
        },
    }
}

/// Start the engine's program and open a session with it.
fn launch(
    installed: &Installed,
    on_progress: impl Fn(ProgressParams) + Send + 'static,
) -> Result<(Client, Child), Error> {
    let unavailable = |error: std::io::Error| Error::EngineUnavailable(error.to_string());
    let mut command = Command::new(&installed.executable);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A console program started from a GUI app on Windows gets a console
    // window of its own, which would flash up whenever the engine starts.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut process = command.spawn().map_err(unavailable)?;
    let (Some(input), Some(output), Some(errors)) = (
        process.stdin.take(),
        process.stdout.take(),
        process.stderr.take(),
    ) else {
        let _ = process.kill();
        return Err(Error::EngineUnavailable(
            "the engine's standard streams could not be opened".to_string(),
        ));
    };
    let id = installed.manifest.id.clone();
    std::thread::Builder::new()
        .name(format!("arto-engine-{id}-stderr"))
        .spawn(move || {
            for line in BufReader::new(errors).lines().map_while(Result::ok) {
                tracing::info!(engine = %id, "{line}");
            }
        })
        .map_err(unavailable)?;
    let client = Client::connect(BufReader::new(output), input, on_progress);
    Ok((client, process))
}

/// Tell the engine the session is over and see it out, off the caller's
/// task.
async fn stop(client: Client, process: Option<Child>) {
    client.exit();
    if let Some(process) = process {
        let _ = tokio::task::spawn_blocking(move || wait_or_kill(process)).await;
    }
}

/// Wait [`GRACE`] for `process` to exit, then kill it.
fn wait_or_kill(mut process: Child) {
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline {
        if !matches!(process.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    tracing::debug!("The engine did not exit in time; killing it");
    let _ = process.kill();
    let _ = process.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fake;
    use arto_config::TranslationSwitch;

    #[test]
    fn a_request_moved_to_another_engine_holds_no_text_of_it() {
        let reached = Reached::default();
        reached.moved_to(1);
        reached.asking.fetch_add(1, Ordering::AcqRel);
        assert_eq!(reached.stuck_on(), Some(1));
        reached.moved_to(2);
        assert_eq!(reached.stuck_on(), None);
    }

    #[test]
    fn a_page_keeps_twice_what_the_engine_translates_at_once_in_flight() {
        assert_eq!(in_flight(None), 2);
        let capabilities = Capabilities {
            concurrency: 8,
            ..Capabilities::default()
        };
        assert_eq!(in_flight(Some(&capabilities)), 16);
        let none = Capabilities {
            concurrency: 0,
            ..Capabilities::default()
        };
        assert_eq!(in_flight(Some(&none)), 2);
    }

    #[test]
    fn a_direction_is_told_to_the_engine_as_the_lens_configured_it() {
        assert_eq!(
            direction_of(&TranslationDirection::Switch(
                TranslationSwitch::JapaneseEnglish
            )),
            Direction::Switch(Switch::JapaneseEnglish)
        );
        assert_eq!(
            direction_of(&TranslationDirection::Fixed {
                from: TranslationSource::Auto,
                to: TranslationLanguage::En,
            }),
            Direction::Fixed {
                from: Source::Auto,
                to: Language::En,
            }
        );
    }

    #[test]
    fn the_first_engine_by_name_is_the_one_the_lenses_run_on_and_drivers_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        fake::install(&store, "wiki", false, b"program");
        assert!(installed_in(&store).is_none());
        fake::install_engine(&store, "zeta", b"program");
        fake::install_engine(&store, "llama", b"program");
        assert_eq!(installed_in(&store).unwrap().manifest.id, "llama");
    }

    #[test]
    fn a_probe_that_was_refused_says_why_this_computer_cannot_run_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let installed = fake::install_engine(&store, "llama", b"program");
        assert_eq!(Probe::of(&installed), None);

        let refused = Probe::Refused {
            code: CPU_UNSUPPORTED,
            message: "this processor lacks dotprod".to_string(),
        };
        store
            .annotate(&installed, serde_json::to_value(&refused).unwrap())
            .unwrap();
        let installed = store.get("llama").unwrap();
        assert_eq!(Probe::of(&installed), Some(refused.clone()));
        assert_eq!(refused.unsupported(), Some("this processor lacks dotprod"));

        let other = Probe::Refused {
            code: DEVICE_UNAVAILABLE,
            message: "no GPU".to_string(),
        };
        assert_eq!(other.unsupported(), None);
    }

    /// Against a fake engine written in Perl, which every Unix has.
    #[cfg(unix)]
    mod running {
        use super::*;

        const FAKE: &str = include_str!("fake_engine.pl");
        const TIMEOUT: Duration = Duration::from_secs(20);

        fn auto() -> BuiltinDevice {
            BuiltinDevice::Auto
        }

        fn cpu() -> BuiltinDevice {
            BuiltinDevice::Cpu
        }

        /// The setting a test flips from CPU to Auto while a request runs.
        static SWITCHED_TO_AUTO: AtomicBool = AtomicBool::new(false);

        fn switchable() -> BuiltinDevice {
            if SWITCHED_TO_AUTO.load(Ordering::Acquire) {
                BuiltinDevice::Auto
            } else {
                BuiltinDevice::Cpu
            }
        }

        /// A manager over a store of its own holding the fake engine, both
        /// leaked: the manager hands out `'static` futures.
        fn fake_manager(
            dir: &tempfile::TempDir,
            below_floor: bool,
            device: fn() -> BuiltinDevice,
        ) -> (&'static Manager, &'static Store) {
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program(below_floor, false).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, device)));
            (manager, store)
        }

        fn program(below_floor: bool, slow: bool) -> String {
            let mut flags = Vec::new();
            if below_floor {
                flags.push("FLOOR");
            }
            if slow {
                flags.push("SLOW");
            }
            program_with(&flags)
        }

        /// The fake engine with the named flags set and the others clear.
        fn program_with(flags: &[&str]) -> String {
            ["FLOOR", "SLOW", "CHATLESS", "NOGPU", "DIES", "LENIENT"]
                .iter()
                .fold(FAKE.to_string(), |program, flag| {
                    program.replace(flag, if flags.contains(flag) { "1" } else { "0" })
                })
        }

        /// Whether a process running `executable` is alive, as `pgrep`
        /// sees it.
        fn runs(executable: &Path) -> bool {
            std::process::Command::new("pgrep")
                .arg("-f")
                .arg(executable)
                .output()
                .is_ok_and(|output| output.status.success())
        }

        fn translate() -> Task {
            Task::Translate(TranslationDirection::Switch(
                TranslationSwitch::JapaneseEnglish,
            ))
        }

        fn chat() -> Task {
            Task::Chat {
                system: None,
                context: None,
            }
        }

        fn texts(words: &[&str]) -> Vec<String> {
            words.iter().map(|word| word.to_string()).collect()
        }

        async fn ask(
            manager: &'static Manager,
            task: Task,
            words: &[&str],
        ) -> Result<Vec<String>, Error> {
            manager
                .complete(Path::new("/model.gguf"), task, texts(words), TIMEOUT)
                .await
        }

        #[tokio::test]
        async fn texts_are_answered_in_order_on_the_device_the_settings_ask_for() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["a", "b", "c"]).await.unwrap(),
                texts(&["auto:A", "auto:B", "auto:C"])
            );
            assert_eq!(
                ask(manager, chat(), &["hello"]).await.unwrap(),
                texts(&["auto:HELLO"])
            );
            manager.stop_blocking();

            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, cpu);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["cpu:A"])
            );
            manager.stop_blocking();
        }

        #[tokio::test]
        async fn when_the_gpu_fails_the_engine_is_started_over_on_the_processor_and_stays_there() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["gpu", "x"]).await.unwrap(),
                texts(&["cpu:GPU", "cpu:X"])
            );
            assert_eq!(
                ask(manager, translate(), &["y"]).await.unwrap(),
                texts(&["cpu:Y"])
            );
            manager.stop_blocking();
        }

        #[tokio::test]
        async fn an_engine_that_dies_under_a_request_is_started_over_on_the_processor() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["die", "x"]).await.unwrap(),
                texts(&["cpu:DIE", "cpu:X"])
            );
            manager.stop_blocking();
        }

        #[tokio::test]
        async fn a_text_the_engine_cannot_translate_keeps_its_original_and_a_chat_fails() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["bad", "ok"]).await.unwrap(),
                texts(&["bad", "auto:OK"])
            );
            assert_eq!(
                ask(manager, chat(), &["bad"]).await,
                Err(Error::InvalidOutput)
            );
            manager.stop_blocking();
        }

        #[tokio::test]
        async fn the_probe_keeps_what_the_engine_offers_with_the_installed_version() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, false, auto);
            let installed = store.get("fake").unwrap();
            let probe = manager.probe(&installed).await.unwrap();
            let Probe::Ready(result) = &probe else {
                panic!("{probe:?}");
            };
            assert_eq!(result.capabilities.concurrency, 2);
            assert_eq!(Probe::of(&store.get("fake").unwrap()), Some(probe));
            assert_eq!(manager.in_flight(), 4);
        }

        #[tokio::test]
        async fn a_processor_below_what_the_engine_needs_is_reported_and_remembered() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, true, auto);
            let installed = store.get("fake").unwrap();
            let probe = manager.probe(&installed).await.unwrap();
            assert_eq!(probe.unsupported(), Some("this processor lacks dotprod"));
            assert_eq!(Probe::of(&store.get("fake").unwrap()), Some(probe));
            assert_eq!(
                ask(manager, translate(), &["a"]).await,
                Err(Error::EngineUnsupported(
                    "this processor lacks dotprod".to_string()
                ))
            );
        }

        #[tokio::test]
        async fn without_an_engine_a_lens_is_told_to_add_one() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            assert_eq!(
                ask(manager, translate(), &["a"]).await,
                Err(Error::NoEngine)
            );
        }

        #[tokio::test]
        async fn every_request_that_the_gpu_failed_under_is_answered_on_the_processor() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            let (first, second) = tokio::join!(
                ask(manager, translate(), &["gpu", "a"]),
                ask(manager, translate(), &["gpu", "b"]),
            );
            assert_eq!(first.unwrap(), texts(&["cpu:GPU", "cpu:A"]));
            assert_eq!(second.unwrap(), texts(&["cpu:GPU", "cpu:B"]));
            manager.stop_blocking();
        }

        #[tokio::test]
        async fn a_request_runs_on_the_engine_installed_now_not_the_one_started_before() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["auto:A"])
            );
            // The same version of another engine that sorts first, and
            // that this processor is below.
            fake::install_engine(store, "another", program(true, false).as_bytes());
            assert_eq!(
                ask(manager, translate(), &["a"]).await,
                Err(Error::EngineUnsupported(
                    "this processor lacks dotprod".to_string()
                ))
            );
        }

        #[tokio::test]
        async fn a_request_cancelled_while_the_engine_starts_ends_the_engine() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            let installed = fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            let cancelled = tokio::time::timeout(
                Duration::from_millis(500),
                ask(manager, translate(), &["a"]),
            )
            .await;
            assert!(cancelled.is_err());
            let deadline = Instant::now() + GRACE + Duration::from_secs(5);
            while runs(&installed.executable) && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(!runs(&installed.executable));
        }

        #[tokio::test]
        async fn an_engine_still_starting_when_arto_quits_is_ended() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            let installed = fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            let running = tokio::spawn(ask(manager, translate(), &["a"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(manager.processes.lock().len(), 1);
            manager.stop_blocking();
            assert!(manager.processes.lock().is_empty());
            running.abort();
            let _ = running.await;
            assert!(!runs(&installed.executable));
        }

        #[tokio::test]
        async fn an_engine_removed_while_a_request_runs_is_ended_and_the_lens_told_there_is_none() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, false, auto);
            let executable = manager.installed().unwrap().executable;
            let running = tokio::spawn(ask(manager, translate(), &["slow", "slow", "slow"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            store.remove("fake").unwrap();
            store.sweep("fake");
            manager.stop_if_replaced().await;
            assert_eq!(running.await.unwrap(), Err(Error::NoEngine));
            assert!(!runs(&executable));
            assert!(!manager.cpu_only.load(Ordering::Acquire));
        }

        #[tokio::test]
        async fn a_probe_still_running_when_the_engine_is_removed_is_ended() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            let installed = fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager: &'static Manager = Box::leak(Box::new(Manager::new(store, auto)));
            let probing = tokio::spawn({
                let installed = installed.clone();
                async move { manager.probe(&installed).await }
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            store.remove("fake").unwrap();
            store.sweep("fake");
            manager.stop_if_replaced().await;
            let asked = Instant::now();
            assert_eq!(probing.await.unwrap(), None);
            assert!(asked.elapsed() < Duration::from_secs(10));
            assert!(manager.processes.lock().is_empty());
            assert!(!runs(&installed.executable));
        }

        #[tokio::test]
        async fn a_probe_of_a_version_since_replaced_leaves_what_the_new_one_said() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, false, auto);
            let old = manager.installed().unwrap();
            let new = fake::install_engine(store, "fake", program_with(&["CHATLESS"]).as_bytes());
            assert!(manager.probe(&new).await.is_some());
            // The old program is still on disk, unswept, so its probe runs
            // to the end; what it says is of a version no longer installed.
            manager.probe(&old).await;
            let kept = Probe::of(&store.get("fake").unwrap()).unwrap();
            let Probe::Ready(result) = kept else {
                panic!("the probe of the installed version was ready");
            };
            assert!(!result.capabilities.chat);
        }

        #[tokio::test]
        async fn an_engine_removed_while_it_starts_is_ended_without_waiting_for_it() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            let installed = fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager: &'static Manager = Box::leak(Box::new(Manager::new(store, auto)));
            let running = tokio::spawn(ask(manager, translate(), &["a"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            store.remove("fake").unwrap();
            store.sweep("fake");
            let asked = Instant::now();
            manager.stop_if_replaced().await;
            assert!(asked.elapsed() < Duration::from_secs(10));
            assert_eq!(running.await.unwrap(), Err(Error::NoEngine));
            assert!(!runs(&installed.executable));
        }

        #[tokio::test]
        async fn a_request_cut_off_by_an_update_still_falls_back_when_the_gpu_fails_after() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program_with(&["LENIENT"]).as_bytes());
            let manager: &'static Manager = Box::leak(Box::new(Manager::new(store, auto)));
            let running = tokio::spawn(ask(manager, translate(), &["slow", "gpu"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            // The update cuts both texts off; the new engine answers the
            // first and fails on the GPU under the second, which ends on
            // the processor.
            let updated = fake::install_engine(store, "fake", program_with(&[]).as_bytes());
            store.sweep("fake");
            manager.probe(&updated).await;
            assert_eq!(
                running.await.unwrap().unwrap(),
                texts(&["auto:SLOW", "cpu:GPU"])
            );
            assert!(manager.cpu_only.load(Ordering::Acquire));
        }

        #[tokio::test]
        async fn a_probe_after_an_update_does_not_wait_for_the_old_engine_to_start() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager: &'static Manager = Box::leak(Box::new(Manager::new(store, auto)));
            let running = tokio::spawn(ask(manager, translate(), &["a"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            let updated = fake::install_engine(store, "fake", program_with(&[]).as_bytes());
            store.sweep("fake");
            let asked = Instant::now();
            assert!(manager.probe(&updated).await.is_some());
            assert!(asked.elapsed() < Duration::from_secs(10));
            assert_eq!(running.await.unwrap().unwrap(), texts(&["auto:A"]));
        }

        #[tokio::test]
        async fn the_timeout_covers_the_wait_for_the_engine_too() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program(false, true).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            let started = Instant::now();
            let outcome = manager
                .complete(
                    Path::new("/model.gguf"),
                    translate(),
                    texts(&["a"]),
                    Duration::from_millis(300),
                )
                .await;
            assert_eq!(outcome, Err(Error::Runtime(TIMED_OUT.to_string())));
            assert!(started.elapsed() < Duration::from_secs(5));
        }

        #[tokio::test]
        async fn an_engine_that_does_not_answer_in_time_is_started_over_for_the_next_request() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            let outcome = manager
                .complete(
                    Path::new("/model.gguf"),
                    translate(),
                    texts(&["hang"]),
                    Duration::from_secs(1),
                )
                .await;
            assert_eq!(outcome, Err(Error::Runtime(TIMED_OUT.to_string())));
            let hung = manager.generations.load(Ordering::Acquire);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["auto:A"])
            );
            assert_eq!(manager.generations.load(Ordering::Acquire), hung + 1);
        }

        #[tokio::test]
        async fn a_lens_is_told_when_the_engine_does_not_offer_what_it_needs() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program_with(&["CHATLESS"]).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            assert_eq!(
                ask(manager, chat(), &["hello"]).await,
                Err(Error::EngineLacks(Ability::Chat))
            );
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["auto:A"])
            );
        }

        #[tokio::test]
        async fn a_request_that_times_out_waiting_for_its_turn_leaves_the_engine_to_the_others() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            let busy = tokio::spawn(ask(manager, translate(), &["slow", "slow"]));
            tokio::time::sleep(Duration::from_millis(300)).await;
            let queued = manager
                .complete(
                    Path::new("/model.gguf"),
                    translate(),
                    texts(&["b"]),
                    Duration::from_millis(100),
                )
                .await;
            assert_eq!(queued, Err(Error::Runtime(TIMED_OUT.to_string())));
            assert_eq!(
                busy.await.unwrap().unwrap(),
                texts(&["auto:SLOW", "auto:SLOW"])
            );
            assert_eq!(manager.generations.load(Ordering::Acquire), 1);
        }

        #[tokio::test]
        async fn a_request_waiting_for_the_engine_starts_it_on_the_device_wanted_once_it_has_its_turn(
        ) {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            let installed = manager.installed().unwrap();
            let held = manager.session.lock().await;
            let waiting = tokio::spawn(async move {
                manager
                    .session_for(&installed)
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            manager.cpu_only.store(true, Ordering::Release);
            drop(held);
            waiting.await.unwrap().unwrap();
            let session = manager.session.lock().await;
            assert_eq!(session.as_ref().unwrap().device, Device::Cpu);
        }

        #[tokio::test]
        async fn an_engine_that_cannot_start_on_the_gpu_is_started_on_the_processor() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program_with(&["NOGPU"]).as_bytes());
            let manager = Box::leak(Box::new(Manager::new(store, auto)));
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["cpu:A"])
            );
            assert!(manager.cpu_only.load(Ordering::Acquire));
        }

        #[tokio::test]
        async fn a_gpu_failure_still_counts_when_another_request_replaced_the_engine_first() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["auto:A"])
            );
            let dying = tokio::spawn(ask(manager, translate(), &["die"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            // Another request finds the engine gone and replaces it on the
            // GPU before the dying request reaches its fallback.
            {
                let mut session = manager.session.lock().await;
                tokio::time::sleep(Duration::from_millis(1500)).await;
                let installed = manager.installed().unwrap();
                let (started, _) = manager.start(&installed, Device::Auto).await.ok().unwrap();
                *session = Some(started);
            }
            assert_eq!(dying.await.unwrap().unwrap(), texts(&["cpu:DIE"]));
            assert!(manager.cpu_only.load(Ordering::Acquire));
        }

        #[tokio::test]
        async fn a_gpu_failure_does_not_wait_for_the_rest_of_the_batch_before_falling_back() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            let started = Instant::now();
            let outcome = manager
                .complete(
                    Path::new("/model.gguf"),
                    translate(),
                    texts(&["gpu", "hang"]),
                    Duration::from_secs(10),
                )
                .await;
            assert_eq!(outcome.unwrap(), texts(&["cpu:GPU", "cpu:HANG"]));
            assert!(started.elapsed() < Duration::from_secs(10));
        }

        #[tokio::test]
        async fn the_idle_engine_is_kept_while_a_request_runs_and_stopped_once_none_does() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, auto);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["auto:A"])
            );
            let long_ago = Instant::now().checked_sub(IDLE).unwrap();
            *manager.last_used.lock() = long_ago;
            let busy = Busy::begin(manager);
            assert!(!manager.stop_if_idle().await);
            assert!(manager.session.lock().await.is_some());
            drop(busy);
            *manager.last_used.lock() = long_ago;
            assert!(manager.stop_if_idle().await);
            assert!(manager.session.lock().await.is_none());
        }

        #[tokio::test]
        async fn a_request_cut_off_by_an_engine_update_goes_on_with_the_engine_installed_now() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, store) = fake_manager(&dir, false, auto);
            let running = tokio::spawn(ask(manager, translate(), &["slow"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            // A new version arrives: installed, the old program swept away
            // and the new one probed, as adding an extension does.
            let updated =
                fake::install_engine(store, "fake", program_with(&["CHATLESS"]).as_bytes());
            store.sweep("fake");
            manager.probe(&updated).await;
            assert_eq!(running.await.unwrap().unwrap(), texts(&["auto:SLOW"]));
        }

        #[tokio::test]
        async fn an_engine_that_dies_while_an_update_replaces_it_is_not_blamed_on_the_gpu() {
            let dir = tempfile::tempdir().unwrap();
            let store: &'static Store = Box::leak(Box::new(Store::new(dir.path())));
            fake::install_engine(store, "fake", program_with(&["DIES"]).as_bytes());
            let manager: &'static Manager = Box::leak(Box::new(Manager::new(store, auto)));
            let running = tokio::spawn(ask(manager, translate(), &["a"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            let updated = fake::install_engine(store, "fake", program_with(&[]).as_bytes());
            store.sweep("fake");
            manager.probe(&updated).await;
            assert_eq!(running.await.unwrap().unwrap(), texts(&["auto:A"]));
            assert!(!manager.cpu_only.load(Ordering::Acquire));
        }

        #[tokio::test]
        async fn a_request_cut_off_by_a_device_change_goes_on_with_the_engine_started_for_it() {
            let dir = tempfile::tempdir().unwrap();
            let (manager, _) = fake_manager(&dir, false, switchable);
            assert_eq!(
                ask(manager, translate(), &["a"]).await.unwrap(),
                texts(&["cpu:A"])
            );
            let running = tokio::spawn(ask(manager, translate(), &["slow"]));
            tokio::time::sleep(Duration::from_millis(100)).await;
            SWITCHED_TO_AUTO.store(true, Ordering::Release);
            assert_eq!(
                ask(manager, translate(), &["b"]).await.unwrap(),
                texts(&["auto:B"])
            );
            assert_eq!(running.await.unwrap().unwrap(), texts(&["auto:SLOW"]));
        }
    }
}
