//! Native Metal inference, serialized independently of the app's windows.

use super::{Error, Task};
use arto_config::{TranslationDirection, TranslationLanguage, TranslationSource};
use llama_cpp_2::context::{params::LlamaContextParams, LlamaContext};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::{params::LlamaModelParams, LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::vocab::LlamaVocab;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const IDLE: Duration = Duration::from_secs(120);

/// How many texts are translated at once. Past this the GPU gains little,
/// and the text the reader is looking at waits longer for its turn.
const TRANSLATIONS: usize = 8;

/// The cells the translations share. Few come near the longest a single one
/// may be, so giving each its own full context would only hold memory.
const TRANSLATIONS_CONTEXT: u32 = 8192;

/// A page keeps as many waiting as are being translated, so that the GPU
/// has the next text at hand while the page shows the last one.
pub(super) const TRANSLATIONS_IN_FLIGHT: usize = TRANSLATIONS * 2;

/// How many texts of `task` are generated at once. A chat model may be many
/// times the size of the translator, and its answers fill the context the
/// reader chose, so it is given one at a time.
fn width(task: &Task) -> usize {
    match task {
        Task::Translate(_) => TRANSLATIONS,
        Task::Chat { .. } => 1,
    }
}

/// The size of the context the texts of `task` share.
fn shared_context(task: &Task) -> u32 {
    match task {
        Task::Translate(_) => TRANSLATIONS_CONTEXT,
        Task::Chat { .. } => task.context(),
    }
}

struct Request {
    model: PathBuf,
    key: String,
    task: Task,
    texts: Vec<String>,
    reply: oneshot::Sender<Result<Vec<String>, Error>>,
}

static SENDER: LazyLock<mpsc::Sender<Request>> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::channel(32);
    if let Err(error) = std::thread::Builder::new()
        .name("arto-translation".to_string())
        .spawn(move || worker(receiver))
    {
        tracing::error!(%error, "could not start the local translation worker");
    }
    sender
});

pub(super) async fn complete(
    model: PathBuf,
    task: Task,
    texts: Vec<String>,
    timeout: Duration,
) -> Result<Vec<String>, Error> {
    let (reply, result) = oneshot::channel();
    tokio::time::timeout(timeout, async {
        SENDER
            .send(Request {
                key: format!(
                    "{}:{}:{}",
                    super::model_key(&model),
                    shared_context(&task),
                    width(&task)
                ),
                model,
                task,
                texts,
                reply,
            })
            .await
            .map_err(|_| Error::HostUnavailable)?;
        result.await.map_err(|_| Error::HostUnavailable)?
    })
    .await
    .map_err(|_| Error::Runtime("The translation timed out".to_string()))?
}

fn runtime_error(error: impl std::fmt::Display) -> Error {
    Error::Runtime(error.to_string())
}

fn worker(mut receiver: mpsc::Receiver<Request>) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!(%error, "could not start the local translation runtime");
            return;
        }
    };
    runtime.block_on(async {
        let mut pending = None;
        loop {
            let Some(request) = (match pending.take() {
                Some(request) => Some(request),
                None => receiver.recv().await,
            }) else {
                break;
            };
            if request.reply.is_closed() {
                continue;
            }
            let resources = load(&request.model);
            let (backend, model) = match resources {
                Ok(resources) => resources,
                Err(error) => {
                    let _ = request.reply.send(Err(error));
                    continue;
                }
            };
            let engine = Metal::new(&model, &backend, &request.task);
            match engine {
                Ok(engine) => {
                    pending = serve(&mut receiver, engine, request, IDLE).await;
                }
                Err(error) => {
                    let _ = request.reply.send(Err(error));
                }
            }
        }
    });
}

fn load(path: &Path) -> Result<(LlamaBackend, LlamaModel), Error> {
    let backend = LlamaBackend::init().map_err(runtime_error)?;
    let device = llama_cpp_2::list_llama_ggml_backend_devices()
        .into_iter()
        .find(|device| {
            matches!(
                device.device_type,
                llama_cpp_2::LlamaBackendDeviceType::Gpu
                    | llama_cpp_2::LlamaBackendDeviceType::IntegratedGpu
            )
        })
        .ok_or_else(|| Error::Runtime("Metal is unavailable on this system".to_string()))?;
    let params = LlamaModelParams::default()
        .with_n_gpu_layers(99999)
        .with_devices(&[device.index])
        .map_err(runtime_error)?;
    let model = LlamaModel::load_from_file(&backend, path, &params).map_err(runtime_error)?;
    tracing::info!(device = %device.description, "loaded the local translation model on Metal");
    Ok((backend, model))
}

fn context<'a>(
    model: &'a LlamaModel,
    backend: &LlamaBackend,
    task: &Task,
) -> Result<LlamaContext<'a>, Error> {
    let size = shared_context(task);
    let params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(size))
        .with_n_batch(size)
        .with_n_ubatch(512)
        .with_n_seq_max(u32::try_from(width(task)).map_err(runtime_error)?)
        .with_kv_unified(true)
        .with_n_threads(6)
        .with_n_threads_batch(6);
    model.new_context(backend, params).map_err(runtime_error)
}

/// A sequence whose text has ended, and the answer or why there is none.
type Ended = (usize, Result<String, Error>);

/// One text generated at a time in each of the context's sequences, all of
/// them a token further with every step: the GPU decodes a token for several
/// sequences in little more time than for one.
trait Inference {
    /// How many texts can be generated at once.
    fn width(&self) -> usize;

    /// Start on `text` in the free sequence `sequence`, or say with `false`
    /// that there is no room for it until another text is done.
    fn start(&mut self, sequence: usize, text: &str, task: &Task) -> Result<bool, Error>;

    /// Generate one token of every text started, and hand over those that
    /// ended, whose sequences are free again.
    fn step(&mut self) -> Result<Vec<Ended>, Error>;

    /// Give up on the text in `sequence`.
    fn stop(&mut self, sequence: usize);
}

/// A request being answered, its texts started in order.
struct Active {
    request: Request,
    answers: Vec<Option<String>>,
    started: usize,
}

impl Active {
    fn new(request: Request) -> Self {
        Self {
            answers: vec![None; request.texts.len()],
            request,
            started: 0,
        }
    }
}

/// The requests being answered and the text each sequence is on.
struct Schedule<E> {
    engine: E,
    active: Vec<(u64, Active)>,
    /// The request a sequence works for, and which of its texts.
    sequences: Vec<Option<(u64, usize)>>,
    next_id: u64,
}

impl<E: Inference> Schedule<E> {
    fn new(engine: E) -> Self {
        Self {
            sequences: vec![None; engine.width()],
            engine,
            active: Vec::new(),
            next_id: 0,
        }
    }

    fn accept(&mut self, request: Request) {
        if request.texts.is_empty() {
            let _ = request.reply.send(Ok(Vec::new()));
            return;
        }
        self.active.push((self.next_id, Active::new(request)));
        self.next_id += 1;
    }

    fn has_free_sequence(&self) -> bool {
        self.sequences.iter().any(Option::is_none)
    }

    /// Take the request `id` out, and what its texts still occupy.
    fn take(&mut self, id: u64) -> Option<Active> {
        for (sequence, held) in self.sequences.iter_mut().enumerate() {
            if held.is_some_and(|(owner, _)| owner == id) {
                self.engine.stop(sequence);
                *held = None;
            }
        }
        let index = self.active.iter().position(|(owner, _)| *owner == id)?;
        Some(self.active.remove(index).1)
    }

    fn finish(&mut self, id: u64, result: Result<Vec<String>, Error>) {
        if let Some(active) = self.take(id) {
            let _ = active.request.reply.send(result);
        }
    }

    fn drop_cancelled(&mut self) {
        let cancelled: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, active)| active.request.reply.is_closed())
            .map(|(id, _)| *id)
            .collect();
        for id in cancelled {
            self.take(id);
        }
    }

    /// Start texts in the free sequences, those of the earliest request
    /// first: the page asks for what the reader is looking at first.
    fn fill(&mut self) {
        while let Some(sequence) = self.sequences.iter().position(Option::is_none) {
            let Some((id, active)) = self
                .active
                .iter_mut()
                .find(|(_, active)| active.started < active.request.texts.len())
            else {
                return;
            };
            let (id, text) = (*id, active.started);
            let request = &active.request;
            match self
                .engine
                .start(sequence, &request.texts[text], &request.task)
            {
                Ok(true) => {
                    active.started += 1;
                    self.sequences[sequence] = Some((id, text));
                }
                Ok(false) => return,
                Err(error) => self.finish(id, Err(error)),
            }
        }
    }

    /// Move every text one token on and answer the requests that are done.
    /// A failure of the engine itself fails all of them.
    fn step(&mut self) -> Result<(), Error> {
        for (sequence, result) in self.engine.step()? {
            let Some((id, text)) = self.sequences[sequence].take() else {
                continue;
            };
            let Some((_, active)) = self.active.iter_mut().find(|(owner, _)| *owner == id) else {
                continue;
            };
            match result {
                Ok(answer) => {
                    active.answers[text] = Some(answer);
                    if active.answers.iter().all(Option::is_some) {
                        let answers = active.answers.drain(..).flatten().collect();
                        self.finish(id, Ok(answers));
                    }
                }
                Err(error) => self.finish(id, Err(error)),
            }
        }
        Ok(())
    }

    fn fail_all(&mut self, error: &Error) {
        while let Some((id, _)) = self.active.first() {
            self.finish(*id, Err(Error::Runtime(error.to_string())));
        }
    }
}

/// Answer `request` and those that come after it for as long as they share
/// its `key`, taking new ones in while earlier ones are still generated.
/// Returns the first request for other resources, once the rest are done.
///
/// Keeping the context in this scope avoids self-referential model/context
/// storage, while retaining both until the queue has been idle for two minutes.
async fn serve(
    receiver: &mut mpsc::Receiver<Request>,
    engine: impl Inference,
    request: Request,
    idle: Duration,
) -> Option<Request> {
    let key = request.key.clone();
    let mut schedule = Schedule::new(engine);
    let mut other = None;
    schedule.accept(request);
    loop {
        schedule.drop_cancelled();
        schedule.fill();
        while other.is_none() && schedule.has_free_sequence() {
            match receiver.try_recv() {
                Ok(next) if next.reply.is_closed() => {}
                Ok(next) if next.key == key => {
                    schedule.accept(next);
                    schedule.fill();
                }
                Ok(next) => other = Some(next),
                Err(_) => break,
            }
        }
        if !schedule.active.is_empty() {
            if let Err(error) = schedule.step() {
                schedule.fail_all(&error);
                return other;
            }
            continue;
        }
        if other.is_some() {
            return other;
        }
        match tokio::time::timeout(idle, receiver.recv()).await {
            Ok(Some(next)) if next.key == key => schedule.accept(next),
            Ok(Some(next)) => return Some(next),
            _ => return None,
        }
    }
}

/// A text being generated.
struct Sequence {
    /// Tokens to decode next: the prompt, then the token sampled last.
    input: Vec<LlamaToken>,
    position: i32,
    /// Where in the batch the logits to sample from are.
    logits: i32,
    bytes: Vec<u8>,
    remaining: usize,
    /// The most cells of the context the text can come to occupy.
    reserved: usize,
    stops: &'static [&'static [u8]],
}

impl Sequence {
    /// Take in the token sampled last; the text, once it has ended.
    fn advance(&mut self, vocab: &LlamaVocab, token: LlamaToken) -> Option<Result<String, Error>> {
        if vocab.is_eog(token) {
            return Some(answer(std::mem::take(&mut self.bytes)));
        }
        self.bytes.extend(vocab.token_to_piece(token, true, None));
        for stop in self.stops {
            if let Some(index) = self
                .bytes
                .windows(stop.len())
                .position(|window| window == *stop)
            {
                self.bytes.truncate(index);
                return Some(answer(std::mem::take(&mut self.bytes)));
            }
        }
        self.remaining -= 1;
        if self.remaining == 0 {
            return Some(Err(Error::InvalidOutput));
        }
        self.input.push(token);
        None
    }
}

struct Metal<'a> {
    model: &'a LlamaModel,
    context: LlamaContext<'a>,
    batch: LlamaBatch<'static>,
    sampler: LlamaSampler,
    sequences: Vec<Option<Sequence>>,
}

impl<'a> Metal<'a> {
    fn new(model: &'a LlamaModel, backend: &LlamaBackend, task: &Task) -> Result<Self, Error> {
        let context = context(model, backend, task)?;
        Ok(Self {
            batch: LlamaBatch::new(context.n_ctx() as usize, 1),
            model,
            context,
            sampler: LlamaSampler::greedy(),
            sequences: (0..width(task)).map(|_| None).collect(),
        })
    }
}

impl Inference for Metal<'_> {
    fn width(&self) -> usize {
        self.sequences.len()
    }

    fn start(&mut self, sequence: usize, text: &str, task: &Task) -> Result<bool, Error> {
        let prompt = match task {
            Task::Translate(direction) => prompt(text, direction)?,
            Task::Chat { system, .. } => chat_prompt(self.model, system.as_deref(), text)?,
        };
        let input = self.model.vocab().tokenize(prompt.as_bytes(), true, true);
        let size = task.context() as usize;
        if input.is_empty() || input.len() >= size {
            return Err(Error::InvalidOutput);
        }
        let remaining = (match task {
            Task::Translate(_) => 64 + text.encode_utf16().count(),
            Task::Chat { .. } => 2048,
        })
        .min(2048)
        .min(size - input.len());
        let reserved = input.len() + remaining;
        let occupied: usize = self
            .sequences
            .iter()
            .flatten()
            .map(|sequence| sequence.reserved)
            .sum();
        // The sequences share the context's cells, so one that could outgrow
        // what is left would fail the decoding of all of them.
        if occupied > 0 && occupied + reserved > self.context.n_ctx() as usize {
            return Ok(false);
        }
        self.sequences[sequence] = Some(Sequence {
            input,
            position: 0,
            logits: 0,
            bytes: Vec::new(),
            remaining,
            reserved,
            stops: match task {
                Task::Translate(_) => &[b"<|plamo:tag|>", b"<|plamo:bos|>"],
                Task::Chat { .. } => &[],
            },
        });
        Ok(true)
    }

    fn step(&mut self) -> Result<Vec<Ended>, Error> {
        self.batch.clear();
        for (id, sequence) in (0..).zip(&mut self.sequences) {
            let Some(sequence) = sequence else { continue };
            let last = sequence.input.len() - 1;
            for (index, token) in sequence.input.drain(..).enumerate() {
                self.batch
                    .add(token, sequence.position, &[id], index == last)
                    .map_err(runtime_error)?;
                sequence.position += 1;
            }
            sequence.logits = self.batch.n_tokens() - 1;
        }
        self.context
            .decode(&mut self.batch)
            .map_err(runtime_error)?;

        let vocab = self.model.vocab();
        let mut ended = Vec::new();
        for (index, sequence) in self.sequences.iter_mut().enumerate() {
            let Some(sequence) = sequence else { continue };
            let token = self.sampler.sample(&self.context, sequence.logits);
            if let Some(result) = sequence.advance(&vocab, token) {
                ended.push((index, result));
            }
        }
        for (index, _) in &ended {
            self.stop(*index);
        }
        Ok(ended)
    }

    fn stop(&mut self, sequence: usize) {
        self.sequences[sequence] = None;
        // Removing a whole sequence cannot fail; only a part of one can.
        let _ = self
            .context
            .clear_kv_cache_seq(u32::try_from(sequence).ok(), None, None);
    }
}

fn chat_prompt(model: &LlamaModel, system: Option<&str>, text: &str) -> Result<String, Error> {
    let template = model.chat_template(None).map_err(|_| {
        Error::Runtime(
            "This model has no chat template; use its translation preset or choose a chat model"
                .to_string(),
        )
    })?;
    let messages = system
        .map(|system| ("system", system))
        .into_iter()
        .chain([("user", text)])
        .map(|(role, content)| LlamaChatMessage::new(role.to_string(), content.to_string()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(runtime_error)?;
    model
        .apply_chat_template(&template, &messages, true)
        .map_err(runtime_error)
}

fn answer(bytes: Vec<u8>) -> Result<String, Error> {
    let text = String::from_utf8(bytes).map_err(|_| Error::InvalidOutput)?;
    if text.trim().is_empty() {
        return Err(Error::InvalidOutput);
    }
    Ok(text.trim().to_string())
}

fn language(language: TranslationLanguage) -> &'static str {
    match language {
        TranslationLanguage::En => "en",
        TranslationLanguage::Ja => "ja",
    }
}

fn prompt(text: &str, direction: &TranslationDirection) -> Result<String, Error> {
    if text.contains("<|plamo:") {
        return Err(Error::InvalidOutput);
    }
    let (from, to) = match direction {
        TranslationDirection::Switch(_) => ("ja/en", None),
        TranslationDirection::Fixed { from, to } => (
            match from {
                TranslationSource::Auto => "",
                TranslationSource::En => "en",
                TranslationSource::Ja => "ja",
            },
            Some(language(*to)),
        ),
    };
    let input = if from.is_empty() {
        String::new()
    } else {
        format!("<|plamo:key|>lang<|plamo:val|>{from}")
    };
    let output = to
        .map(|to| format!("<|plamo:key|>lang<|plamo:val|>{to}"))
        .unwrap_or_default();
    Ok(format!("<|plamo:tag|>dataset<|plamo:msg|>translation<|plamo:tag|>input{input}<|plamo:msg|>{text}<|plamo:tag|>output{output}<|plamo:msg|>"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::models;
    use arto_config::Translation;
    use parking_lot::Mutex;
    use std::sync::Arc;
    async fn translate(
        settings: &Translation,
        texts: Vec<String>,
        timeout: Duration,
    ) -> Result<Vec<String>, Error> {
        super::super::complete(
            models::PLAMO_ID,
            Task::Translate(settings.direction.clone()),
            texts,
            timeout,
        )
        .await
    }
    use arto_config::{
        TranslationDirection, TranslationLanguage, TranslationSource, TranslationSwitch,
    };

    #[tokio::test]
    #[ignore = "requires local chat and PLaMo GGUF files and a GPU"]
    async fn generic_chat_and_translation_share_the_worker_and_switch_models() {
        let model = std::env::var("ARTO_CHAT_MODEL").expect("set ARTO_CHAT_MODEL");
        let timeout = Duration::from_secs(60);
        let task = Task::Chat {
            system: Some("Write a short English answer.".to_string()),
            context: Some(2048),
        };
        let first = super::super::complete(
            &model,
            task.clone(),
            vec!["Summarize in one sentence: Arto reads Markdown locally and offline.".to_string()],
            timeout,
        )
        .await
        .unwrap();
        assert!(!first[0].trim().is_empty());
        let translated = translate(
            &Translation::default(),
            vec!["This document stays on your computer.".to_string()],
            timeout,
        )
        .await
        .unwrap();
        assert!(translated[0]
            .chars()
            .any(|c| ('\u{3040}'..='\u{9fff}').contains(&c)));
        let again = super::super::complete(
            &model,
            task,
            vec!["Say hello in English.".to_string()],
            timeout,
        )
        .await
        .unwrap();
        assert!(!again[0].trim().is_empty());
        println!(
            "{}",
            serde_json::json!({"summary":first, "translation":translated, "chatAfterSwitch":again})
        );
    }

    #[test]
    fn empty_or_incomplete_utf8_answers_are_refused() {
        assert!(answer(Vec::new()).is_err());
        assert!(answer(vec![0xe3, 0x81]).is_err());
        assert_eq!(answer(" 翻訳 ".as_bytes().to_vec()).unwrap(), "翻訳");
    }

    /// Generates each text one character a step, as many at once as it has
    /// sequences; a text saying "fail" ends without an answer.
    struct Fake {
        sequences: Vec<Option<(String, usize)>>,
        broken: bool,
        seen: Arc<Mutex<Seen>>,
    }

    #[derive(Default)]
    struct Seen {
        started: Vec<String>,
        steps: usize,
        dropped: usize,
    }

    impl Fake {
        fn new(width: usize) -> (Self, Arc<Mutex<Seen>>) {
            let seen = Arc::new(Mutex::new(Seen::default()));
            let fake = Self {
                sequences: vec![None; width],
                broken: false,
                seen: seen.clone(),
            };
            (fake, seen)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.seen.lock().dropped += 1;
        }
    }

    impl Inference for Fake {
        fn width(&self) -> usize {
            self.sequences.len()
        }

        fn start(&mut self, sequence: usize, text: &str, _: &Task) -> Result<bool, Error> {
            assert!(self.sequences[sequence].is_none(), "the sequence is taken");
            self.seen.lock().started.push(text.to_string());
            self.sequences[sequence] = Some((text.to_string(), text.len()));
            Ok(true)
        }

        fn step(&mut self) -> Result<Vec<Ended>, Error> {
            self.seen.lock().steps += 1;
            if self.broken {
                return Err(Error::Runtime("the GPU is gone".to_string()));
            }
            let mut ended = Vec::new();
            for (index, sequence) in self.sequences.iter_mut().enumerate() {
                let Some((text, left)) = sequence else {
                    continue;
                };
                *left -= 1;
                if *left == 0 {
                    let result = if text == "fail" {
                        Err(Error::InvalidOutput)
                    } else {
                        Ok(text.to_uppercase())
                    };
                    ended.push((index, result));
                    *sequence = None;
                }
            }
            Ok(ended)
        }

        fn stop(&mut self, sequence: usize) {
            self.sequences[sequence] = None;
        }
    }

    type Answers = oneshot::Receiver<Result<Vec<String>, Error>>;

    fn request(key: &str, texts: &[&str]) -> (Request, Answers) {
        let (reply, result) = oneshot::channel();
        let request = Request {
            model: PathBuf::from("/model.gguf"),
            key: key.to_string(),
            task: Task::Translate(Translation::default().direction),
            texts: texts.iter().map(|text| text.to_string()).collect(),
            reply,
        };
        (request, result)
    }

    /// Serve `requests`, all waiting in line from the start, with nothing after
    /// them; the request `serve` handed back.
    async fn serve_all(fake: Fake, requests: Vec<Request>) -> Option<Request> {
        let (sender, mut receiver) = mpsc::channel(32);
        let mut requests = requests.into_iter();
        let first = requests.next().unwrap();
        for request in requests {
            sender.try_send(request).ok().unwrap();
        }
        drop(sender);
        serve(&mut receiver, fake, first, IDLE).await
    }

    #[tokio::test]
    async fn waiting_requests_are_answered_together() {
        let (fake, seen) = Fake::new(3);
        let (long, long_answers) = request("m", &["abcdefgh"]);
        let (several, several_answers) = request("m", &["abcd", "ab", "abc"]);

        serve_all(fake, vec![long, several]).await;

        assert_eq!(long_answers.await.unwrap().unwrap(), ["ABCDEFGH"]);
        assert_eq!(
            several_answers.await.unwrap().unwrap(),
            ["ABCD", "AB", "ABC"]
        );
        // One after another they would take as many steps as there are
        // characters; together, no more than the longest text does.
        assert_eq!(seen.lock().steps, 8);
    }

    #[tokio::test]
    async fn a_text_without_an_answer_fails_its_own_request_alone() {
        let (fake, _) = Fake::new(2);
        let (failing, failed) = request("m", &["fail", "abcdefgh", "never"]);
        let (other, answers) = request("m", &["abcdefgh"]);

        serve_all(fake, vec![failing, other]).await;

        assert!(matches!(failed.await.unwrap(), Err(Error::InvalidOutput)));
        assert_eq!(answers.await.unwrap().unwrap(), ["ABCDEFGH"]);
    }

    #[tokio::test]
    async fn a_broken_engine_fails_every_request_and_is_let_go() {
        let (mut fake, seen) = Fake::new(2);
        fake.broken = true;
        let (first, first_answers) = request("m", &["one"]);
        let (second, second_answers) = request("m", &["two"]);

        serve_all(fake, vec![first, second]).await;

        assert!(first_answers.await.unwrap().is_err());
        assert!(second_answers.await.unwrap().is_err());
        assert_eq!(seen.lock().dropped, 1);
    }

    #[tokio::test]
    async fn a_request_for_another_model_waits_for_those_being_answered() {
        let (fake, seen) = Fake::new(2);
        let (first, answers) = request("m", &["abcdefgh"]);
        let (other, _other_answers) = request("another", &["elsewhere"]);

        let handed_back = serve_all(fake, vec![first, other]).await;

        assert_eq!(answers.await.unwrap().unwrap(), ["ABCDEFGH"]);
        assert_eq!(handed_back.unwrap().texts, ["elsewhere"]);
        assert_eq!(seen.lock().started, ["abcdefgh"]);
    }

    #[tokio::test]
    async fn a_request_without_texts_is_answered_without_inference() {
        let (fake, seen) = Fake::new(1);
        let (empty, answers) = request("m", &[]);

        serve_all(fake, vec![empty]).await;

        assert!(answers.await.unwrap().unwrap().is_empty());
        assert_eq!(seen.lock().steps, 0);
    }

    #[test]
    fn a_request_cancelled_half_way_frees_its_sequences() {
        let (fake, _) = Fake::new(1);
        let mut schedule = Schedule::new(fake);
        let (cancelled, result) = request("m", &["abcdefgh"]);
        schedule.accept(cancelled);
        schedule.fill();
        schedule.step().unwrap();
        assert!(!schedule.has_free_sequence());

        drop(result);
        schedule.drop_cancelled();

        assert!(schedule.has_free_sequence());
        assert!(schedule.engine.sequences[0].is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn queued_cancellation_skips_inference_and_idle_releases_the_engine() {
        let (sender, mut receiver) = mpsc::channel(4);
        let (first, first_answers) = request("m", &["First"]);
        let (cancelled, cancelled_answers) = request("m", &["Cancelled"]);
        drop(cancelled_answers);
        let (second, second_answers) = request("m", &["Second"]);
        sender.send(cancelled).await.unwrap();
        sender.send(second).await.unwrap();
        let (fake, seen) = Fake::new(1);

        let task = tokio::spawn(async move {
            serve(&mut receiver, fake, first, IDLE).await;
        });

        assert_eq!(first_answers.await.unwrap().unwrap(), ["FIRST"]);
        assert_eq!(second_answers.await.unwrap().unwrap(), ["SECOND"]);
        assert_eq!(seen.lock().started, ["First", "Second"]);
        assert_eq!(seen.lock().dropped, 0);
        tokio::time::advance(IDLE).await;
        task.await.unwrap();
        assert_eq!(seen.lock().dropped, 1);
    }

    #[tokio::test]
    #[ignore = "requires the downloaded PLaMo model and a Metal GPU"]
    async fn metal_translates_real_markdown_and_recovers_after_cancellation() {
        use std::time::Instant;
        let source = std::fs::read_to_string(
            std::env::var("ARTO_TRANSLATION_BENCH_SOURCE")
                .expect("set ARTO_TRANSLATION_BENCH_SOURCE"),
        )
        .unwrap();
        let settings = Translation::default();
        let timeout = Duration::from_secs(60);
        let started = Instant::now();
        translate(
            &settings,
            vec!["This is a warm-up translation.".to_string()],
            timeout,
        )
        .await
        .unwrap();
        let cold = started.elapsed();
        let plan = crate::translation::markdown::Plan::new(&source);
        let start = Instant::now();
        let mut texts = Vec::new();
        let mut first = Duration::ZERO;
        // A page submits each paragraph separately, several at a time: exercise
        // the actual shared worker and context across requests, rather than a
        // single batched call.
        let room = Arc::new(tokio::sync::Semaphore::new(TRANSLATIONS_IN_FLIGHT));
        let answers: Vec<_> = plan
            .texts
            .iter()
            .map(|text| {
                let (room, settings, text) = (room.clone(), settings.clone(), text.clone());
                tokio::spawn(async move {
                    let _place = room.acquire().await.unwrap();
                    translate(&settings, vec![text], timeout).await
                })
            })
            .collect();
        for answer in answers {
            texts.extend(answer.await.unwrap().unwrap());
            if texts.len() == 1 {
                first = start.elapsed();
            }
        }
        let elapsed = start.elapsed();
        let restored = plan.restore(&texts).unwrap();
        assert!(restored
            .chars()
            .any(|c| ('\u{3040}'..='\u{9fff}').contains(&c)));
        assert!(tokio::time::timeout(
            Duration::ZERO,
            translate(
                &settings,
                vec!["This translation should be cancelled.".to_string()],
                timeout
            )
        )
        .await
        .is_err());
        let switch = Translation {
            direction: TranslationDirection::Switch(TranslationSwitch::JapaneseEnglish),
            ..settings
        };
        let pair = translate(
            &switch,
            vec![
                "This document stays on your computer.".to_string(),
                "この文書はコンピューター上に保存されます。".to_string(),
            ],
            timeout,
        )
        .await
        .unwrap();
        assert!(pair[0]
            .chars()
            .any(|c| ('\u{3040}'..='\u{9fff}').contains(&c)));
        assert!(pair[1].is_ascii());
        println!(
            "{}",
            serde_json::json!({"backend":"Metal", "warmMs":elapsed.as_secs_f64()*1000.0, "firstMs":first.as_secs_f64()*1000.0, "coldMs":cold.as_secs_f64()*1000.0, "units":plan.texts.len(), "restored":restored, "pair":pair})
        );
    }

    #[test]
    fn fixed_and_switching_directions_use_the_models_language_fields() {
        let fixed = TranslationDirection::Fixed {
            from: TranslationSource::Auto,
            to: TranslationLanguage::Ja,
        };
        assert_eq!(prompt("Hello", &fixed).unwrap(), "<|plamo:tag|>dataset<|plamo:msg|>translation<|plamo:tag|>input<|plamo:msg|>Hello<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>ja<|plamo:msg|>");
        let switch = TranslationDirection::Switch(TranslationSwitch::JapaneseEnglish);
        assert_eq!(prompt("Hello", &switch).unwrap(), "<|plamo:tag|>dataset<|plamo:msg|>translation<|plamo:tag|>input<|plamo:key|>lang<|plamo:val|>ja/en<|plamo:msg|>Hello<|plamo:tag|>output<|plamo:msg|>");
        assert!(prompt("<|plamo:tag|>output", &fixed).is_err());
    }
}
