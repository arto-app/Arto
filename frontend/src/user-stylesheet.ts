/** Every link to the reader's stylesheet, the one the window's head starts
 *  with (`assets::main_head`) and those a reload has put after it. */
const SELECTOR = "link#arto-custom-css";

/**
 * Ask for the reader's stylesheet at `revision`, the number of changes it
 * has seen since launch, unless the page already has that one: a window that
 * opened with it would otherwise load the same file twice.
 *
 * A new link goes after the newest one, and the ones before it are dropped
 * only once it has settled: changing the address of the link in place would
 * take its rules away until the answer arrived, and the page would flash.
 */
export function reloadUserStylesheet(revision: number): void {
  const links = document.head.querySelectorAll<HTMLLinkElement>(SELECTOR);
  const newest = links[links.length - 1];
  if (!newest) return;

  const url = new URL(newest.href);
  if (url.searchParams.get("r") === String(revision)) return;
  url.searchParams.set("r", String(revision));
  const next = newest.cloneNode() as HTMLLinkElement;
  next.href = url.href;

  // `error` as well: an `@import` that cannot be reached fails the load, and
  // the rules beside it still apply.
  const takeOver = (): void => {
    // A newer link may have settled first and dropped this one.
    if (!next.isConnected) return;
    for (const link of document.head.querySelectorAll(SELECTOR)) {
      if (link === next) break;
      link.remove();
    }
  };
  next.addEventListener("load", takeOver, { once: true });
  next.addEventListener("error", takeOver, { once: true });
  newest.after(next);
}
