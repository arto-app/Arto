import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { heldByPrint } from "./print-hold";
import * as changes from "./changes";
import { refreshReadingPosition } from "./reading-position";
import { renderCoordinator } from "./render-coordinator";
import { refresh as refreshStickyHeads } from "./sticky-table-head";

let printing = false;
let frames: FrameRequestCallback[] = [];

/** Run the frames asked for so far, and say what they changed in the page. */
function writes(): number {
  const seen = new MutationObserver(() => {});
  seen.observe(document.body, { subtree: true, childList: true, attributes: true });
  const due = frames;
  frames = [];
  for (const frame of due) frame(0);
  const records = seen.takeRecords().length;
  seen.disconnect();
  return records;
}

beforeEach(() => {
  printing = true;
  frames = [];
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "print" && printing }));
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
  document.body.innerHTML = `
    <div class="content-area"><div class="content"><div class="markdown-viewer">
      <article class="markdown-body"><h1 id="a">A</h1><picture><source media="(prefers-color-scheme: dark)" srcset="d.png" /><img src="l.png" /></picture><table><thead><tr><th>A</th></tr></thead></table></article>
      <div data-arto-change-marks="true"></div>
    </div></div></div>`;
  // A table that would have its header held.
  const table = document.querySelector("table")!;
  table.getBoundingClientRect = () => ({ height: 5000 }) as DOMRect;
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("while the page is printed", () => {
  test("what is held runs once the print is done, and once", () => {
    const redo = vi.fn();
    expect(heldByPrint(redo)).toBe(true);
    expect(heldByPrint(redo)).toBe(true);
    expect(redo).not.toHaveBeenCalled();

    window.dispatchEvent(new Event("afterprint"));
    window.dispatchEvent(new Event("afterprint"));
    expect(redo).toHaveBeenCalledTimes(1);
  });

  test("nothing is held on screen", () => {
    printing = false;
    const redo = vi.fn();
    expect(heldByPrint(redo)).toBe(false);
    window.dispatchEvent(new Event("afterprint"));
    expect(redo).not.toHaveBeenCalled();
  });

  test.each([
    ["the reading position", refreshReadingPosition],
    ["the headers of long tables", refreshStickyHeads],
    ["the document", () => renderCoordinator.scheduleRender()],
  ])("%s is left as it is, and seen to after", (_, refresh) => {
    refresh();
    expect(writes()).toBe(0);

    printing = false;
    window.dispatchEvent(new Event("afterprint"));
    expect(writes()).toBeGreaterThan(0);
  });

  test("the marks of what changed are left as they are", () => {
    const layer = document.querySelector("[data-arto-change-marks]")!;
    layer.innerHTML = "<i></i>";
    changes.redraw();
    expect(layer.innerHTML).toBe("<i></i>");
  });
});
