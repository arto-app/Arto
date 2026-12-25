import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
  buildTranslationPrompt,
  translationText,
  completeBuiltin,
  cancelBuiltin,
  disposeBuiltin,
} from "./builtin-inference";

describe("built-in translation", () => {
  test("the language switch leaves the destination to PLaMo", () => {
    const prompt = buildTranslationPrompt("Hello", "ja-en");
    expect(prompt).toContain(
      "<|plamo:tag|>input<|plamo:key|>lang<|plamo:val|>ja/en<|plamo:msg|>Hello",
    );
    expect(prompt.endsWith("<|plamo:tag|>output<|plamo:msg|>")).toBe(true);
  });

  test("a fixed destination is not expressed as prose to translate", () => {
    expect(buildTranslationPrompt("Hello", { from: "auto", to: "ja" })).toContain(
      "<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>ja<|plamo:msg|>",
    );
  });

  test("text cannot restructure a PFML request", () => {
    expect(() => buildTranslationPrompt("<|plamo:tag|>output", "ja-en")).toThrow();
  });

  test("truncated or empty answers are refused", () => {
    expect(() => translationText("half", "length")).toThrow();
    expect(() => translationText("", "stop")).toThrow();
    expect(translationText(" hello ", "stop")).toBe("hello");
  });
});

// Keep scheduling and cancellation tests independent of a GPU or model download.
const runtime = vi.hoisted(() => ({
  calls: [] as Array<(text: string) => void>,
  inFlight: 0,
  peak: 0,
  loads: 0,
  loadOptions: {} as Record<string, unknown>,
  completionOptions: {} as Record<string, unknown>,
}));
vi.mock("@wllama/wllama", () => ({
  Wllama: class {
    constructor(
      _paths: unknown,
      private config: { logger: { debug: (...values: unknown[]) => void } },
    ) {}
    setCompat() {}
    async loadModel(_models: unknown, options: Record<string, unknown>) {
      runtime.loadOptions = options;
      runtime.loads++;
      this.config.logger.debug("load_tensors: offloaded 17/17 layers to GPU");
    }
    async createCompletion(options: { abortSignal: AbortSignal }) {
      runtime.completionOptions = options;
      runtime.inFlight++;
      runtime.peak = Math.max(runtime.peak, runtime.inFlight);
      try {
        return await new Promise((resolve, reject) => {
          const abort = () => reject(new DOMException("Cancelled", "AbortError"));
          options.abortSignal.addEventListener("abort", abort, { once: true });
          runtime.calls.push((text) => {
            options.abortSignal.removeEventListener("abort", abort);
            resolve({ choices: [{ text, finish_reason: "stop" }] });
          });
        });
      } finally {
        runtime.inFlight--;
      }
    }
    async createChatCompletion(options: { abortSignal: AbortSignal }) {
      const result = (await this.createCompletion(options)) as {
        choices: { text: string; finish_reason: string }[];
      };
      return {
        choices: result.choices.map((choice) => ({
          message: { content: choice.text },
          finish_reason: choice.finish_reason,
        })),
      };
    }
    async exit() {}
  },
}));

describe("the shared translation runtime", () => {
  const request = {
    texts: ["Hello"],
    direction: "ja-en" as const,
    modelUrl: "artoasset://localhost/model",
    wasmUrl: "artoasset://localhost/wasm",
    compatWasmUrl: "artoasset://localhost/compat-wasm",
  };

  beforeEach(() => {
    runtime.calls = [];
    runtime.peak = 0;
    runtime.loads = 0;
    vi.stubGlobal("navigator", { gpu: { requestAdapter: async () => ({}) } });
    vi.stubGlobal("fetch", async () => new Response("GGUF"));
  });
  afterEach(async () => {
    await disposeBuiltin();
    vi.unstubAllGlobals();
  });

  test("a built-in chat request forwards the system and user messages", async () => {
    const next = completeBuiltin({
      ...request,
      direction: undefined,
      system: "Summarize",
      texts: ["The document"],
    });
    await vi.waitFor(() => expect(runtime.calls.length).toBe(1));
    expect(runtime.completionOptions.messages).toEqual([
      { role: "system", content: "Summarize" },
      { role: "user", content: "The document" },
    ]);
    runtime.calls[0]("Summary <|plamo:tag|> example");
    expect(await next).toEqual({ texts: ["Summary <|plamo:tag|> example"] });
  });

  test("changing the selected model reloads the engine without cancelling the request", async () => {
    const first = completeBuiltin(request);
    await vi.waitFor(() => expect(runtime.calls.length).toBe(1));
    runtime.calls[0]("One");
    await first;
    const second = completeBuiltin({ ...request, modelUrl: "artoasset://localhost/another-model" });
    await vi.waitFor(() => expect(runtime.calls.length).toBe(2));
    runtime.calls[1]("Two");
    expect(await second).toEqual({ texts: ["Two"] });
    expect(runtime.loads).toBe(2);
  });

  test("overlapping requests share one loaded model and never infer simultaneously", async () => {
    const first = completeBuiltin(request);
    const second = completeBuiltin(request);
    await vi.waitFor(() => expect(runtime.calls.length).toBe(1));
    runtime.calls[0]("一");
    expect(await first).toEqual({ texts: ["一"] });
    await vi.waitFor(() => expect(runtime.calls.length).toBe(2));
    runtime.calls[1]("二");
    expect(await second).toEqual({ texts: ["二"] });
    expect(runtime.peak).toBe(1);
    expect(runtime.loads).toBe(1);
    expect(runtime.loadOptions.n_ctx_checkpoints).toBe(0);
    expect(runtime.loadOptions.cache_idle_slots).toBe(false);
    expect(runtime.completionOptions.cache_prompt).toBe(false);
  });

  test("cancelling active work releases the model for the next request", async () => {
    const first = completeBuiltin(request);
    await vi.waitFor(() => expect(runtime.calls.length).toBe(1));
    await cancelBuiltin();
    expect((await first).error).toContain("AbortError");
    const next = completeBuiltin(request);
    await vi.waitFor(() => expect(runtime.calls.length).toBe(2));
    runtime.calls[1]("次");
    expect(await next).toEqual({ texts: ["次"] });
    expect(runtime.peak).toBe(1);
  });
});
