/**
 * Whether the page is being printed, in which case `redo` runs once it is done.
 *
 * For anything that measures the page and writes to it when its size changes.
 * A print lays the page out for paper, which is such a change, and WebKit goes
 * on running scripts between that and drawing the sheets. A write in between
 * makes the layout stale, and WebKit draws nothing at all on a stale one: every
 * sheet comes out blank, from a print that says it succeeded. Nor would what is
 * measured be of any use, being the paper's.
 */
export function heldByPrint(redo: () => void): boolean {
  if (!window.matchMedia("print").matches) {
    return false;
  }
  window.addEventListener("afterprint", redo, { once: true });
  return true;
}
