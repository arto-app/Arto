/** The local translation host. Its weights and Wasm are served by Arto, never a CDN. */
import { Wllama } from "@wllama/wllama";

export type TranslationDirection = "ja-en" | { from: "auto" | "en" | "ja"; to: "en" | "ja" };
const STOP = ["<|plamo:tag|>", "<|plamo:bos|>"];

export function buildTranslationPrompt(text: string, direction: TranslationDirection): string {
  if (text.includes("<|plamo:")) throw new Error("The text contains a reserved PFML token");
  const input =
    direction === "ja-en"
      ? "<|plamo:tag|>input<|plamo:key|>lang<|plamo:val|>ja/en"
      : direction.from === "auto"
        ? "<|plamo:tag|>input"
        : `<|plamo:tag|>input<|plamo:key|>lang<|plamo:val|>${direction.from}`;
  const output =
    direction === "ja-en"
      ? "<|plamo:tag|>output"
      : `<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>${direction.to}`;
  return `<|plamo:tag|>dataset<|plamo:msg|>translation${input}<|plamo:msg|>${text}${output}<|plamo:msg|>`;
}

export function completionText(text: string, finish: string | null | undefined): string {
  if (finish !== "stop") throw new Error("The model did not finish");
  if (!text.trim()) throw new Error("The model returned an empty answer");
  return text.trim();
}

export function translationText(text: string, finish: string | null | undefined): string {
  let result = text;
  for (const stop of STOP) result = result.split(stop)[0];
  return completionText(result, finish);
}

interface Request {
  texts: string[];
  direction?: TranslationDirection;
  system?: string | null;
  contextLength?: number;
  modelUrl: string;
  wasmUrl: string;
  compatWasmUrl: string;
}

let engine: Promise<Wllama> | undefined;
let engineKey: string | undefined;
let active: AbortController | undefined;
let running: Promise<{ texts?: string[]; error?: string }> | undefined;

async function load(request: Request): Promise<Wllama> {
  const gpu = (navigator as Navigator & { gpu?: { requestAdapter(): Promise<unknown> } }).gpu;
  if (!gpu || !(await gpu.requestAdapter()))
    throw new Error("WebGPU is unavailable on this system");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let offloaded = false;
  const log = (...values: unknown[]) => {
    const line = values.map(String).join(" ");
    const matched = line.match(/offloaded (\d+)\/(\d+) layers to GPU/);
    if (matched) offloaded = Number(matched[1]) > 0 && matched[1] === matched[2];
  };
  const current = new Wllama(
    { default: request.wasmUrl },
    { logger: { debug: log, log, warn: log, error: log } },
  );
  current.setCompat({ wasm: request.compatWasmUrl });
  const loading = (async () => {
    const response = await fetch(request.modelUrl);
    if (!response.ok) throw new Error(`The model could not be read (${response.status})`);
    const model = await response.blob();
    await current.loadModel([model], {
      n_ctx: request.contextLength ?? 4096,
      n_threads: 1,
      n_parallel: 1,
      n_gpu_layers: 99999,
      // SWA checkpoints read GPU state back to Wasm; unrelated translations
      // cannot reuse that state. The pinned package patch forwards this option.
      n_ctx_checkpoints: 0,
      cache_idle_slots: false,
      n_cache_reuse: 0,
    });
    if (!offloaded) throw new Error("The model could not be fully loaded on WebGPU");
    return current;
  })();
  try {
    return await Promise.race([
      loading,
      new Promise<never>((_, reject) => {
        timer = setTimeout(
          () => reject(new Error("The local model did not load within 60 seconds")),
          60_000,
        );
      }),
    ]);
  } catch (error) {
    void current.exit().catch(() => {});
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

export async function cancelBuiltin(): Promise<void> {
  active?.abort();
  await running;
}

export async function disposeBuiltin(): Promise<void> {
  active?.abort();
  const previous = engine;
  engine = undefined;
  engineKey = undefined;
  if (previous) await previous.then((current) => current.exit()).catch(() => {});
}

export function completeBuiltin(request: Request): Promise<{ texts?: string[]; error?: string }> {
  const previous = running;
  const next = (async () => {
    await previous;
    return execute(request);
  })();
  running = next;
  void next.finally(() => {
    if (running === next) running = undefined;
  });
  return next;
}

async function execute(request: Request): Promise<{ texts?: string[]; error?: string }> {
  const key = `${request.modelUrl}:${request.contextLength ?? 4096}`;
  if (engineKey !== key) {
    await disposeBuiltin();
    engineKey = key;
  }
  const controller = new AbortController();
  active = controller;
  try {
    engine ??= load(request).catch((error) => {
      engine = undefined;
      throw error;
    });
    const current = await engine;
    const texts: string[] = [];
    for (const text of request.texts) {
      controller.signal.throwIfAborted();
      if (request.direction) {
        const completion = await current.createCompletion({
          prompt: buildTranslationPrompt(text, request.direction),
          max_tokens: Math.min(2048, 64 + text.length),
          cache_prompt: false,
          temperature: 0,
          stop: STOP,
          abortSignal: controller.signal,
        });
        const choice = completion.choices[0];
        texts.push(translationText(choice?.text ?? "", choice?.finish_reason));
      } else {
        const messages = [];
        if (request.system) messages.push({ role: "system" as const, content: request.system });
        messages.push({ role: "user" as const, content: text });
        const completion = await current.createChatCompletion({
          messages,
          max_tokens: 2048,
          temperature: 0,
          cache_prompt: false,
          abortSignal: controller.signal,
        });
        const choice = completion.choices[0];
        texts.push(completionText(choice?.message.content ?? "", choice?.finish_reason));
      }
    }
    return { texts };
  } catch (error) {
    if (!controller.signal.aborted) await disposeBuiltin();
    return { error: String(error) };
  } finally {
    if (active === controller) active = undefined;
  }
}
