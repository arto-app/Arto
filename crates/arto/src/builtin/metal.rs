//! Native Metal inference, serialized independently of the app's windows.

use super::{Error, Task};
use arto_config::{TranslationDirection, TranslationLanguage, TranslationSource};
use llama_cpp_2::context::{params::LlamaContextParams, LlamaContext};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::{params::LlamaModelParams, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const IDLE: Duration = Duration::from_secs(120);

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
                key: format!("{}:{}", super::model_key(&model), task.context()),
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
            let context = context(&model, &backend, request.task.context());
            match context {
                Ok(context) => {
                    pending = serve(
                        &mut receiver,
                        Metal {
                            model: &model,
                            context,
                        },
                        request,
                        IDLE,
                    )
                    .await;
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
    size: u32,
) -> Result<LlamaContext<'a>, Error> {
    let params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(size))
        .with_n_batch(size)
        .with_n_ubatch(512)
        .with_n_threads(6)
        .with_n_threads_batch(6);
    model.new_context(backend, params).map_err(runtime_error)
}

trait Inference {
    fn translate(
        &mut self,
        texts: &[String],
        task: &Task,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, Error>;
}

/// Keeping the context in this scope avoids self-referential model/context
/// storage, while retaining both until the queue has been idle for two minutes.
async fn serve(
    receiver: &mut mpsc::Receiver<Request>,
    mut engine: impl Inference,
    mut request: Request,
    idle: Duration,
) -> Option<Request> {
    let key = request.key.clone();
    loop {
        if !request.reply.is_closed() {
            let result =
                engine.translate(&request.texts, &request.task, &|| request.reply.is_closed());
            let failed = matches!(&result, Err(Error::Runtime(_))) && !request.reply.is_closed();
            let _ = request.reply.send(result);
            if failed {
                return None;
            }
        }
        match tokio::time::timeout(idle, receiver.recv()).await {
            Ok(Some(next)) if next.key == key => request = next,
            Ok(Some(next)) => return Some(next),
            _ => return None,
        }
    }
}

struct Metal<'a> {
    model: &'a LlamaModel,
    context: LlamaContext<'a>,
}

impl Inference for Metal<'_> {
    fn translate(
        &mut self,
        texts: &[String],
        task: &Task,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, Error> {
        texts
            .iter()
            .map(|text| self.one(text, task, cancelled))
            .collect()
    }
}

impl Metal<'_> {
    fn one(
        &mut self,
        text: &str,
        task: &Task,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, Error> {
        if cancelled() {
            return Err(Error::Runtime("The translation was cancelled".to_string()));
        }
        let prompt = match task {
            Task::Translate(direction) => prompt(text, direction)?,
            Task::Chat { system, .. } => {
                use llama_cpp_2::model::LlamaChatMessage;
                let template = self.model.chat_template(None).map_err(|_| Error::Runtime("This model has no chat template; use its translation preset or choose a chat model".to_string()))?;
                let mut messages = Vec::new();
                if let Some(system) = system {
                    messages.push(
                        LlamaChatMessage::new("system".to_string(), system.clone())
                            .map_err(runtime_error)?,
                    );
                }
                messages.push(
                    LlamaChatMessage::new("user".to_string(), text.to_string())
                        .map_err(runtime_error)?,
                );
                self.model
                    .apply_chat_template(&template, &messages, true)
                    .map_err(runtime_error)?
            }
        };
        let vocab = self.model.vocab();
        let tokens = vocab.tokenize(prompt.as_bytes(), true, true);
        if tokens.is_empty() || tokens.len() >= task.context() as usize {
            return Err(Error::InvalidOutput);
        }
        self.context.clear_kv_cache();
        let mut batch = LlamaBatch::new(task.context() as usize, 1);
        let count = i32::try_from(tokens.len()).map_err(runtime_error)?;
        for (position, token) in (0..count).zip(tokens) {
            batch
                .add(token, position, &[0], position == count - 1)
                .map_err(runtime_error)?;
        }
        self.context.decode(&mut batch).map_err(runtime_error)?;
        let mut sampler = LlamaSampler::greedy();
        let mut bytes = Vec::new();
        let limit = (match task {
            Task::Translate(_) => 64 + text.encode_utf16().count(),
            Task::Chat { .. } => 2048,
        })
        .min(2048)
        .min(task.context() as usize - count as usize);
        for offset in 0..limit {
            if cancelled() {
                return Err(Error::Runtime("The translation was cancelled".to_string()));
            }
            let token = sampler.sample(&self.context, batch.n_tokens() - 1);
            sampler.accept(token);
            if vocab.is_eog(token) {
                return answer(bytes);
            }
            bytes.extend(vocab.token_to_piece(token, true, None));
            let stops: &[&[u8]] = if matches!(task, Task::Translate(_)) {
                &[b"<|plamo:tag|>", b"<|plamo:bos|>"]
            } else {
                &[]
            };
            for stop in stops {
                if let Some(index) = bytes.windows(stop.len()).position(|window| window == *stop) {
                    bytes.truncate(index);
                    return answer(bytes);
                }
            }
            batch.clear();
            batch
                .add(
                    token,
                    count + i32::try_from(offset).map_err(runtime_error)?,
                    &[0],
                    true,
                )
                .map_err(runtime_error)?;
            self.context.decode(&mut batch).map_err(runtime_error)?;
        }
        Err(Error::InvalidOutput)
    }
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

    #[tokio::test(start_paused = true)]
    async fn queued_cancellation_skips_inference_and_idle_releases_the_engine() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        struct Fake {
            calls: Arc<AtomicUsize>,
            dropped: Arc<AtomicUsize>,
        }
        impl Drop for Fake {
            fn drop(&mut self) {
                self.dropped.fetch_add(1, Ordering::SeqCst);
            }
        }
        impl Inference for Fake {
            fn translate(
                &mut self,
                texts: &[String],
                _: &Task,
                _: &dyn Fn() -> bool,
            ) -> Result<Vec<String>, Error> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(texts.to_vec())
            }
        }
        let (sender, mut receiver) = mpsc::channel(4);
        let request = |text: &str| {
            let (reply, result) = oneshot::channel();
            (
                Request {
                    model: PathBuf::from("/model.gguf"),
                    key: "model:4096".to_string(),
                    task: Task::Translate(Translation::default().direction),
                    texts: vec![text.to_string()],
                    reply,
                },
                result,
            )
        };
        let (first, result1) = request("First");
        let (cancelled, cancelled_result) = request("Cancelled");
        drop(cancelled_result);
        let (second, result2) = request("Second");
        sender.send(cancelled).await.unwrap();
        sender.send(second).await.unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let fake = Fake {
            calls: calls.clone(),
            dropped: dropped.clone(),
        };
        let task = tokio::spawn(async move {
            serve(&mut receiver, fake, first, IDLE).await;
        });
        assert_eq!(result1.await.unwrap().unwrap(), ["First"]);
        assert_eq!(result2.await.unwrap().unwrap(), ["Second"]);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        tokio::time::advance(IDLE).await;
        task.await.unwrap();
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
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
        // A page submits each paragraph separately: exercise the actual shared
        // worker and context across requests, rather than a single batched call.
        for text in &plan.texts {
            texts.extend(
                translate(&settings, vec![text.clone()], timeout)
                    .await
                    .unwrap(),
            );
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
