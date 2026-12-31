import { applyPictureTheme } from "@arto-app/markdown/picture-theme";
import * as htmlEmbedRenderer from "@arto-app/markdown/html-embed-renderer";
import * as mathRenderer from "@arto-app/markdown/math-renderer";
import { currentTheme } from "@arto-app/markdown/theme";
import * as mermaidRenderer from "@arto-app/markdown/mermaid-renderer";
import * as syntaxHighlighter from "@arto-app/markdown/syntax-highlighter";
import * as codeCopy from "@arto-app/markdown/code-copy";
import * as taskTicks from "./task-ticks";
import * as viewportQueue from "@arto-app/markdown/viewport-queue";
import { heldByPrint } from "./print-hold";
import * as scrollAnchor from "./scroll-anchor";
import * as focusMode from "./focus-mode";

/**
 * The rendered documents this coordinator draws. A body marked
 * `data-arto-apart` — a link's preview — is set like a page but drawn by
 * whoever put it there: redrawing it here would clear what it drew, and
 * draw it by the page's rules rather than its own.
 */
const PAGE_BODIES = ".markdown-body:not([data-arto-apart])";

/**
 * Setup single-click listeners for Image blocks.
 * - Math blocks: Click handled by math-renderer during rendering
 * - Mermaid blocks: Click handled by mermaid-renderer during rendering
 * - Image blocks (`img`): Single-click opens Image window
 */
function setupSpecialBlockListeners(markdownBody: Element): void {
  // Image single-click listener
  markdownBody.querySelectorAll("img").forEach((img) => {
    // Skip if already has listener
    if (img.dataset.listenersAttached === "true") {
      return;
    }

    // Skip images inside links to avoid conflicting with link navigation
    if (img.closest("a")) {
      return;
    }

    // Hover styling (cursor, opacity, outline) is handled by CSS via
    // .markdown-body img[data-listeners-attached="true"]:hover in image-window.css
    img.addEventListener("click", () => {
      // `currentSrc` is the candidate the browser picked, which inside a
      // <picture> or with a srcset is not what the `src` attribute holds:
      // the window has to show the variant on screen.
      const src = img.currentSrc || img.getAttribute("src");
      const alt = img.getAttribute("alt");
      if (src && typeof window.handleImageWindowOpen === "function") {
        window.handleImageWindowOpen(src, alt);
      }
    });

    img.dataset.listenersAttached = "true";
  });
}

class RenderCoordinator {
  #rafId: number | null = null;
  /**
   * How many batch renders are in flight.
   *
   * A count rather than a flag: a batch render spans several frames now that
   * it waits for the blocks on screen to be drawn, which is long enough for a
   * second render to start inside that window. With a flag the inner render's
   * completion would drop the guard while the outer one is still writing.
   */
  #batchDepth = 0;
  /** Whether the viewport queue is drawing a block right now. */
  #queueDrawing = false;

  /**
   * Whether anything this class is responsible for is writing to the DOM.
   *
   * Both a batch render and a queued job write, and they overlap: a job for
   * a block near the viewport starts while the batch that registered it is
   * still finishing. One flag for both would let whichever finished first
   * drop the guard for the other.
   */
  get #isRendering(): boolean {
    return this.#batchDepth > 0 || this.#queueDrawing;
  }
  #hasPendingMutations = false;
  #pendingMutationRetries = 0;
  /** What the documents held when the last batch render took them up. */
  #takenUp = new WeakSet<Node>();
  #renderCompleteCallbacks: Array<() => void> = [];
  #observer: MutationObserver | null = null;
  /**
   * Attributes whose changes alone are not new content.
   *
   * Focus mode's marks are among them from the start: they move as the reader
   * scrolls, a picture of where they are rather than a change
   * to the document, and rendering the whole document again for each would be
   * a pass per block scrolled past.
   */
  #inertAttributes = new Set<string>([focusMode.CURRENT, focusMode.DRAWN]);
  /** Selectors of subtrees whose changes are not new content. */
  #inertSubtrees: string[] = [];
  #beforePrint: (() => void) | null = null;

  // Safety limit to prevent infinite render loops caused by
  // renderers modifying the DOM (e.g., Mermaid SVG insertion).
  // In practice, data-rendered/data-highlighted guards on individual
  // renderers terminate the cycle after 1-2 iterations.
  static readonly #MAX_PENDING_RETRIES = 3;

  // Upper bound on how long a batch render waits for the viewport queue to
  // draw the screen. Without it a reader who keeps scrolling would keep the
  // queue busy, and the render-complete callbacks — which a scroll restore
  // waits on — would never fire.
  static readonly #MAX_SETTLE_FRAMES = 30;

  init(): void {
    this.#observer = new MutationObserver((mutations) => {
      mutations = mutations.filter((m) => this.#isContent(m));
      if (mutations.length === 0) {
        return;
      }

      // Defer mutations that arrive while rendering to avoid cascade.
      // They will be re-scheduled after the current render completes.
      if (this.#isRendering) {
        // Unless every one of them stayed inside a block the queue is
        // drawing, in which case they are that drawing and there is nothing
        // new to render. Deferring those would replay them as a full pass
        // over the document each time the queue goes idle — once per frame
        // of scrolling, on the document the queue exists to make fast.
        if (mutations.length > 0 && mutations.every((m) => viewportQueue.isDrawing(m.target))) {
          return;
        }
        this.#hasPendingMutations = true;
        return;
      }

      console.debug("RenderCoordinator: Content change detected, scheduling render");
      this.scheduleRender();
    });

    this.#observer.observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
    });
    console.debug("RenderCoordinator: MutationObserver set up on document.body");

    // A block drawn while the reader scrolls writes to the DOM, and without
    // this the observer above reads that as new content and pays for a pass
    // over the whole document — per block, on the document this exists to
    // make fast. The queue is the same kind of rendering as a batch render,
    // so it takes the same guard.
    viewportQueue.setActivityListener((active) => {
      this.#queueDrawing = active;
      if (!active && this.#batchDepth === 0) {
        this.#processPendingMutations();
      }
    });

    // Best effort for a print the app did not start itself. A listener cannot
    // delay the capture — the flush is asynchronous and `beforeprint` is not
    // awaited — so a print driven by the app goes through
    // `window.Arto.print.prepare`, which awaits the same flush before the
    // dialog opens.
    this.#beforePrint = () => {
      void viewportQueue.flush();
    };
    window.addEventListener("beforeprint", this.#beforePrint);

    // Schedule an initial render
    this.scheduleRender();
  }

  /**
   * Say that a change to attribute `name` alone is not new content.
   *
   * For an attribute that only changes how a block is drawn, set by
   * something reacting to layout: rendering again would find nothing to do,
   * yet pay for a pass over the whole document and fire the render-complete
   * callbacks — which is what set the attribute in the first place.
   */
  ignoreAttribute(name: string): void {
    this.#inertAttributes.add(name);
  }

  /**
   * Say that nothing inside elements matching `selector` is content.
   *
   * For a layer drawn over the page by something reacting to it — the marks
   * of what changed since last read — which rendering again would only have
   * to draw again.
   */
  ignoreWithin(selector: string): void {
    this.#inertSubtrees.push(selector);
  }

  #isContent(mutation: MutationRecord): boolean {
    const target = mutation.target;
    const element = target instanceof Element ? target : target.parentElement;
    if (this.#inertSubtrees.some((selector) => element?.closest(selector))) {
      return false;
    }
    if (mutation.type === "childList" && this.#onlyInertNodes(mutation)) {
      return false;
    }
    return !(
      mutation.type === "attributes" &&
      mutation.attributeName !== null &&
      this.#inertAttributes.has(mutation.attributeName)
    );
  }

  /** A subtree put in or taken out whole: its parent is outside it. */
  #onlyInertNodes(mutation: MutationRecord): boolean {
    const nodes = [...Array.from(mutation.addedNodes), ...Array.from(mutation.removedNodes)];
    return (
      nodes.length > 0 &&
      nodes.every(
        (node) =>
          node instanceof Element && this.#inertSubtrees.some((selector) => node.matches(selector)),
      )
    );
  }

  destroy(): void {
    viewportQueue.setActivityListener(null);
    if (this.#beforePrint) {
      window.removeEventListener("beforeprint", this.#beforePrint);
      this.#beforePrint = null;
    }
    if (this.#observer) {
      this.#observer.disconnect();
      this.#observer = null;
    }
    if (this.#rafId !== null) {
      cancelAnimationFrame(this.#rafId);
      this.#rafId = null;
    }
  }

  scheduleRender(): void {
    if (this.#rafId !== null) {
      return; // Already scheduled
    }
    this.#rafId = requestAnimationFrame(() => {
      this.#rafId = null;
      this.#executeBatchRender();
    });
  }

  /**
   * Register a one-time callback to be called when the next render completes.
   * Used for restoring scroll position after Mermaid/KaTeX rendering.
   */
  onRenderComplete(callback: () => void): void {
    this.#renderCompleteCallbacks.push(callback);
  }

  #fireRenderCompleteCallbacks(): void {
    const callbacks = this.#renderCompleteCallbacks;
    this.#renderCompleteCallbacks = [];
    for (const callback of callbacks) {
      try {
        callback();
      } catch (error) {
        console.error("RenderCoordinator: Error in render complete callback:", error);
      }
    }
  }

  /**
   * Wait until the queued work for the blocks on screen has run.
   *
   * An IntersectionObserver reports after the frame's animation callbacks,
   * so two frames pass before the jobs for what is already visible have even
   * started; `idle()` then waits for those to finish. Jobs for blocks the
   * reader has not reached stay queued, so this does not wait for the
   * document.
   */
  async #renderedNearViewport(): Promise<void> {
    await new Promise<void>((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    });
    // The queue drains one block at a time, so nothing is running in the gap
    // between two jobs and a single `idle()` returns there — after the first
    // block on screen rather than after the screen. Keep waiting while the
    // queue still holds work it considers near, bounded so that a reader who
    // scrolls into new blocks cannot hold the render open indefinitely.
    for (
      let frame = 0;
      frame < RenderCoordinator.#MAX_SETTLE_FRAMES && viewportQueue.busy();
      frame++
    ) {
      await viewportQueue.idle();
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    }
  }

  async #executeBatchRender(): Promise<void> {
    // Drawing for a print sets this off as well, after the drawing is done.
    if (heldByPrint(() => this.scheduleRender())) {
      return;
    }
    // A batch render is the one moment the document is known to have changed,
    // so it is where the queue sheds the blocks of the document it replaced
    // and the anchor's and focus mode's block lists are declared stale. None of
    // them writes to the DOM, so all stay outside the guard: raising `#batchDepth` before
    // anything that can throw without a `finally` under it would leave the
    // guard raised for good, and every later mutation deferred for ever.
    viewportQueue.prune();
    scrollAnchor.invalidateBlocks();
    focusMode.invalidateUnits();

    const markdownBodies = document.querySelectorAll(PAGE_BODIES);
    if (markdownBodies.length === 0) {
      this.#fireRenderCompleteCallbacks();
      this.#processPendingMutations();
      return;
    }

    this.#takenUp = new WeakSet(
      Array.from(markdownBodies).flatMap((body) => Array.from(body.childNodes)),
    );
    this.#batchDepth++;
    try {
      await Promise.all(
        Array.from(markdownBodies).map(async (markdownBody) => {
          applyPictureTheme(markdownBody);
          mathRenderer.renderMath(markdownBody);
          syntaxHighlighter.highlightCodeBlocks(markdownBody);
          await mermaidRenderer.renderDiagrams(markdownBody);
          htmlEmbedRenderer.renderHtmlEmbeds(markdownBody, currentTheme);
          codeCopy.addCopyButtons(markdownBody);
          taskTicks.refresh(markdownBody);
          setupSpecialBlockListeners(markdownBody);
        }),
      );
      // The renderers only queued their work, so the document is untouched
      // at this point. The callbacks are the signal that heights have
      // stopped moving — a scroll position is restored against them — so
      // wait for the screen the reader is looking at to be drawn. Only the
      // blocks near the viewport are involved; the rest stay queued.
      await this.#renderedNearViewport();
      console.debug("RenderCoordinator: Batch render completed");
    } catch (error) {
      console.error("RenderCoordinator: Error during batch render:", error);
    } finally {
      this.#batchDepth--;
      this.#fireRenderCompleteCallbacks();
      this.#processPendingMutations();
    }
  }

  /**
   * Whether a document on the page shares nothing with what the last batch
   * render took up. Dropping a render then would leave the reader a document
   * nothing has been drawn in, with no later change to put it right.
   *
   * Told by what is there rather than by the mutations: a renderer adds to a
   * document and draws inside its blocks, and only a document put in place of
   * another leaves none of the blocks that were there.
   */
  #documentReplaced(): boolean {
    return Array.from(document.querySelectorAll(PAGE_BODIES)).some(
      (body) =>
        body.hasChildNodes() &&
        !Array.from(body.childNodes).some((node) => this.#takenUp.has(node)),
    );
  }

  #processPendingMutations(): void {
    if (!this.#hasPendingMutations) {
      this.#pendingMutationRetries = 0;
      return;
    }

    this.#hasPendingMutations = false;
    this.#pendingMutationRetries++;

    if (this.#pendingMutationRetries > RenderCoordinator.#MAX_PENDING_RETRIES) {
      if (this.#documentReplaced()) {
        this.#pendingMutationRetries = 0;
        this.scheduleRender();
        return;
      }
      console.warn(
        `RenderCoordinator: Max pending mutation retries (${RenderCoordinator.#MAX_PENDING_RETRIES}) reached, breaking potential loop`,
      );
      this.#pendingMutationRetries = 0;
      return;
    }

    console.debug(
      `RenderCoordinator: Processing deferred mutations (attempt ${this.#pendingMutationRetries})`,
    );
    this.scheduleRender();
  }
}

export const renderCoordinator = new RenderCoordinator();

/** @internal */
export const _internal = { RenderCoordinator };
