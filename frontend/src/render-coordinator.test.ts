import { describe, test, expect, vi, beforeEach, afterEach } from "vitest";

// Mock external renderer dependencies before import
vi.mock("@arto-app/markdown/math-renderer", () => ({
  renderMath: vi.fn(),
}));
vi.mock("@arto-app/markdown/syntax-highlighter", () => ({
  highlightCodeBlocks: vi.fn(),
}));
vi.mock("@arto-app/markdown/mermaid-renderer", () => ({
  renderDiagrams: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@arto-app/markdown/code-copy", () => ({
  addCopyButtons: vi.fn(),
}));

import { _internal } from "./render-coordinator";
import * as mathRenderer from "@arto-app/markdown/math-renderer";
import * as syntaxHighlighter from "@arto-app/markdown/syntax-highlighter";
import * as mermaidRenderer from "@arto-app/markdown/mermaid-renderer";
import * as codeCopy from "@arto-app/markdown/code-copy";

const { RenderCoordinator } = _internal;

// Capture rAF callbacks for manual flushing.
//
// Drains repeatedly: a batch render waits for two frames before it reports
// itself complete, so one pass would leave the second frame unfired and the
// render never finishing. Yielding between passes lets the awaits in
// between resolve.
let rafCallbacks: Array<() => void> = [];
async function flushRaf(): Promise<void> {
  for (let pass = 0; pass < 10 && rafCallbacks.length > 0; pass++) {
    const callbacks = rafCallbacks;
    rafCallbacks = [];
    for (const cb of callbacks) {
      cb();
    }
    // A macrotask, so that every microtask the render chained resolves and
    // the frames it asks for next are in the list by the following pass.
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

// Track MutationObserver instances to prevent cross-test leakage
let trackedObservers: MutationObserver[] = [];
const OriginalMutationObserver = globalThis.MutationObserver;

beforeEach(() => {
  // Disconnect all MutationObservers from previous tests
  for (const obs of trackedObservers) {
    obs.disconnect();
  }
  trackedObservers = [];

  rafCallbacks = [];
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    const id = rafCallbacks.length + 1;
    rafCallbacks.push(() => cb(0));
    return id;
  });
  vi.stubGlobal(
    "MutationObserver",
    class extends OriginalMutationObserver {
      constructor(callback: MutationCallback) {
        super(callback);
        trackedObservers.push(this);
      }
    },
  );
  document.body.innerHTML = "";
  vi.clearAllMocks();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("RenderCoordinator", () => {
  describe("scheduleRender", () => {
    test("schedules a rAF callback", () => {
      const coordinator = new RenderCoordinator();
      coordinator.scheduleRender();
      expect(rafCallbacks.length).toBe(1);
    });

    test("deduplicates multiple calls before rAF fires", () => {
      const coordinator = new RenderCoordinator();
      coordinator.scheduleRender();
      coordinator.scheduleRender();
      coordinator.scheduleRender();
      expect(rafCallbacks.length).toBe(1);
    });

    test("allows new schedule after rAF callback executes", async () => {
      const coordinator = new RenderCoordinator();
      coordinator.scheduleRender();
      await flushRaf();

      coordinator.scheduleRender();
      expect(rafCallbacks.length).toBe(1);
    });
  });

  describe("#executeBatchRender", () => {
    test("calls all renderers when .markdown-body exists", async () => {
      document.body.innerHTML = '<div class="markdown-body">content</div>';
      const coordinator = new RenderCoordinator();

      coordinator.scheduleRender();
      await flushRaf();
      // Allow async rendering to complete
      await vi.waitFor(() => {
        expect(mathRenderer.renderMath).toHaveBeenCalledOnce();
      });

      expect(syntaxHighlighter.highlightCodeBlocks).toHaveBeenCalledOnce();
      expect(mermaidRenderer.renderDiagrams).toHaveBeenCalledOnce();
      expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
    });

    test("passes markdown-body element to each renderer", async () => {
      document.body.innerHTML = '<div class="markdown-body">content</div>';
      const markdownBody = document.querySelector(".markdown-body")!;
      const coordinator = new RenderCoordinator();

      coordinator.scheduleRender();
      await flushRaf();
      await vi.waitFor(() => {
        expect(mathRenderer.renderMath).toHaveBeenCalledWith(markdownBody);
      });

      expect(syntaxHighlighter.highlightCodeBlocks).toHaveBeenCalledWith(markdownBody);
      expect(mermaidRenderer.renderDiagrams).toHaveBeenCalledWith(markdownBody);
      expect(codeCopy.addCopyButtons).toHaveBeenCalledWith(markdownBody);
    });

    test("skips rendering when no .markdown-body exists", async () => {
      document.body.innerHTML = "<div>no markdown here</div>";
      const coordinator = new RenderCoordinator();

      coordinator.scheduleRender();
      await flushRaf();
      // Give async a tick to settle
      await new Promise((r) => setTimeout(r, 0));

      expect(mathRenderer.renderMath).not.toHaveBeenCalled();
      expect(mermaidRenderer.renderDiagrams).not.toHaveBeenCalled();
    });

    test("handles multiple .markdown-body elements", async () => {
      document.body.innerHTML = `
        <div class="markdown-body">first</div>
        <div class="markdown-body">second</div>
      `;
      const coordinator = new RenderCoordinator();

      coordinator.scheduleRender();
      await flushRaf();
      await vi.waitFor(() => {
        expect(mathRenderer.renderMath).toHaveBeenCalledTimes(2);
      });

      expect(mermaidRenderer.renderDiagrams).toHaveBeenCalledTimes(2);
    });
  });

  describe("init", () => {
    test("schedules an initial render", () => {
      const coordinator = new RenderCoordinator();
      coordinator.init();
      expect(rafCallbacks.length).toBe(1);
    });

    test("sets up MutationObserver that triggers render on DOM changes", async () => {
      document.body.innerHTML = '<div class="markdown-body"></div>';
      const coordinator = new RenderCoordinator();
      coordinator.init();
      // Flush the initial render
      await flushRaf();
      // Wait for the full async render cycle to complete (including finally block)
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      // Flush microtask queue so #isRendering = false in the finally block
      await new Promise((r) => setTimeout(r, 0));

      vi.clearAllMocks();

      // Trigger a DOM mutation
      const child = document.createElement("p");
      child.textContent = "new content";
      document.body.querySelector(".markdown-body")!.appendChild(child);

      // MutationObserver fires asynchronously
      await vi.waitFor(() => {
        expect(rafCallbacks.length).toBe(1);
      });
    });

    test("a change to an attribute declared inert is not new content", async () => {
      document.body.innerHTML = '<div class="markdown-body"><table></table></div>';
      const coordinator = new RenderCoordinator();
      coordinator.ignoreAttribute("data-inert");
      coordinator.init();
      await flushRaf();
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      await new Promise((r) => setTimeout(r, 0));

      const table = document.body.querySelector("table")!;
      table.setAttribute("data-inert", "");
      await new Promise((r) => setTimeout(r, 0));
      expect(rafCallbacks.length).toBe(0);

      // Any other attribute still is.
      table.setAttribute("data-other", "");
      await vi.waitFor(() => {
        expect(rafCallbacks.length).toBe(1);
      });
    });

    test("a change inside a subtree declared its own is not new content", async () => {
      document.body.innerHTML =
        '<div class="markdown-viewer"><div class="markdown-body"><p>x</p></div><div class="layer"></div></div>';
      const coordinator = new RenderCoordinator();
      coordinator.ignoreWithin(".layer");
      coordinator.init();
      await flushRaf();
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      await new Promise((r) => setTimeout(r, 0));

      const layer = document.body.querySelector(".layer")!;
      layer.append(document.createElement("div"));
      layer.firstElementChild!.setAttribute("style", "top: 1px");
      await new Promise((r) => setTimeout(r, 0));
      expect(rafCallbacks.length).toBe(0);

      // The page itself still is.
      document.body.querySelector("p")!.append("y");
      await vi.waitFor(() => {
        expect(rafCallbacks.length).toBe(1);
      });
    });

    test("an element of a subtree declared its own coming and going is not new content", async () => {
      document.body.innerHTML = '<div class="markdown-body"><p>x</p></div>';
      const coordinator = new RenderCoordinator();
      coordinator.ignoreWithin("[data-tip]");
      coordinator.init();
      await flushRaf();
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      await new Promise((r) => setTimeout(r, 0));

      const tip = document.createElement("div");
      tip.dataset.tip = "";
      document.body.append(tip);
      tip.textContent = "said";
      tip.hidden = true;
      tip.remove();
      await new Promise((r) => setTimeout(r, 0));

      expect(rafCallbacks.length).toBe(0);
    });

    test("an element outside the place a subtree was declared for is still content", async () => {
      document.body.innerHTML = '<div class="markdown-body"><p>x</p></div>';
      const coordinator = new RenderCoordinator();
      coordinator.ignoreWithin("body > [data-tip]");
      coordinator.init();
      await flushRaf();
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      await new Promise((r) => setTimeout(r, 0));

      const inDocument = document.createElement("div");
      inDocument.dataset.tip = "";
      document.querySelector(".markdown-body")!.append(inDocument);
      await new Promise((r) => setTimeout(r, 0));

      expect(rafCallbacks.length).toBe(1);
    });

    test("leaves focus mode's marks alone, which are not content", async () => {
      document.body.innerHTML = '<div class="markdown-body"><p>one</p></div>';
      const coordinator = new RenderCoordinator();
      coordinator.init();
      await flushRaf();
      await vi.waitFor(() => {
        expect(codeCopy.addCopyButtons).toHaveBeenCalledOnce();
      });
      await new Promise((r) => setTimeout(r, 0));
      vi.clearAllMocks();

      const schedule = vi.spyOn(coordinator, "scheduleRender");
      const body = document.body.querySelector(".markdown-body")!;
      body.setAttribute("data-focus-drawn", "");
      body.querySelector("p")!.setAttribute("data-focus-current", "");
      // The observer's callback is a microtask; a macrotask is past it.
      await new Promise((r) => setTimeout(r, 0));
      expect(schedule).not.toHaveBeenCalled();

      body.setAttribute("data-other", "");
      await vi.waitFor(() => {
        expect(schedule).toHaveBeenCalled();
      });
    });
  });

  describe("onRenderComplete", () => {
    test("fires callback after successful render", async () => {
      document.body.innerHTML = '<div class="markdown-body">content</div>';
      const coordinator = new RenderCoordinator();
      const callback = vi.fn();

      coordinator.onRenderComplete(callback);
      coordinator.scheduleRender();
      await flushRaf();
      await vi.waitFor(() => {
        expect(callback).toHaveBeenCalledOnce();
      });
    });

    test("callbacks are one-time (cleared after firing)", async () => {
      document.body.innerHTML = '<div class="markdown-body">content</div>';
      const coordinator = new RenderCoordinator();
      const callback = vi.fn();

      coordinator.onRenderComplete(callback);
      coordinator.scheduleRender();
      await flushRaf();
      await vi.waitFor(() => {
        expect(callback).toHaveBeenCalledOnce();
      });

      // Second render should not fire the callback again
      coordinator.scheduleRender();
      await flushRaf();
      await new Promise((r) => setTimeout(r, 0));
      expect(callback).toHaveBeenCalledOnce();
    });

    test("error in one callback does not prevent others from firing", async () => {
      document.body.innerHTML = '<div class="markdown-body">content</div>';
      const coordinator = new RenderCoordinator();
      const errorCallback = vi.fn(() => {
        throw new Error("callback error");
      });
      const normalCallback = vi.fn();

      coordinator.onRenderComplete(errorCallback);
      coordinator.onRenderComplete(normalCallback);
      coordinator.scheduleRender();
      await flushRaf();
      await vi.waitFor(() => {
        expect(normalCallback).toHaveBeenCalledOnce();
      });

      expect(errorCallback).toHaveBeenCalledOnce();
    });

    test("still fired when no .markdown-body exists (no-op render completes)", async () => {
      document.body.innerHTML = "<div>no markdown</div>";
      const coordinator = new RenderCoordinator();
      const callback = vi.fn();

      coordinator.onRenderComplete(callback);
      coordinator.scheduleRender();
      await flushRaf();
      await new Promise((r) => setTimeout(r, 0));

      // Callbacks fire even on no-op renders to prevent leaking
      // registered callbacks that would fire at unexpected later times.
      expect(callback).toHaveBeenCalledOnce();
    });
  });

  describe("MutationObserver guard during rendering", () => {
    test("bounds the cascade a renderer's own mutations set off", async () => {
      document.body.innerHTML = '<div class="markdown-body"></div>';

      // Make mermaidRenderer.renderDiagrams trigger a DOM mutation while rendering
      vi.mocked(mermaidRenderer.renderDiagrams).mockImplementation(async (el) => {
        // Simulate Mermaid adding SVG content (DOM mutation during render)
        const svg = document.createElement("div");
        svg.className = "mermaid-svg";
        (el as Element).appendChild(svg);
      });

      const coordinator = new RenderCoordinator();
      coordinator.init();

      // A renderer that writes to the DOM makes the observer fire, which
      // would schedule the next render, which would write again. The guard
      // does not stop the first re-run — the mutation is real and something
      // has to look at it — it stops the cascade, after at most
      // #MAX_PENDING_RETRIES follow-ups. Draining every frame here proves it
      // terminates rather than looping.
      await flushRaf();
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(mermaidRenderer.renderDiagrams).toHaveBeenCalledTimes(4);

      // And nothing is left scheduled once it has settled.
      await flushRaf();
      expect(rafCallbacks.length).toBe(0);
    });

    test.each([0, 1, 2, 3, 4])(
      "draws a document that replaced another during a render, after %i renders that each found something new",
      async (busy) => {
        const frame = async (): Promise<void> => {
          const callbacks = rafCallbacks;
          rafCallbacks = [];
          for (const cb of callbacks) cb();
          await new Promise((resolve) => setTimeout(resolve, 0));
        };
        document.body.innerHTML =
          '<div id="chrome"></div><article class="markdown-body"><p>old</p></article>';
        const drawn: Array<string | null> = [];
        vi.mocked(mathRenderer.renderMath).mockImplementation((body) => {
          drawn.push(body.textContent);
        });
        const coordinator = new RenderCoordinator();
        coordinator.init();
        await frame();

        for (let i = 0; i < busy; i++) {
          document.querySelector("#chrome")!.setAttribute("data-n", String(i));
          await new Promise((resolve) => setTimeout(resolve, 0));
          const before = drawn.length;
          for (let k = 0; k < 10 && drawn.length === before; k++) await frame();
        }
        document.querySelector(".markdown-body")!.innerHTML = "<p>new</p>";
        await new Promise((resolve) => setTimeout(resolve, 0));
        await flushRaf();
        await flushRaf();

        expect(drawn[drawn.length - 1]).toBe("new");
        expect(rafCallbacks.length).toBe(0);
        coordinator.destroy();
      },
    );
  });
});
