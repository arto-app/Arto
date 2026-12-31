import { readFileSync } from "node:fs";
import path from "node:path";
import { beforeEach, describe, expect, test } from "vitest";

/** `element.matches`, with the `:not(.content *)` that happy-dom cannot read. */
function matches(element: Element, selectors: string): boolean {
  const inDocument = Boolean(element.parentElement?.closest(".content"));
  return selectors
    .split(",")
    .map((selector) => selector.trim())
    .filter((selector) => selector && !(inDocument && selector.endsWith(OUTSIDE_THE_DOCUMENT)))
    .some((selector) => element.matches(selector.replace(OUTSIDE_THE_DOCUMENT, "")));
}

const OUTSIDE_THE_DOCUMENT = ":not(.content *)";

/**
 * What `print.css` sets `property` to on `selector`'s element, the rules
 * taken in the order they are written.
 *
 * Selectors only, not the cascade: happy-dom applies no print media, and what
 * goes wrong here is a rule matching an element it was not written for.
 */
function printed(selector: string, property: string): string | undefined {
  const element = document.querySelector(selector);
  if (!element) throw new Error(`nothing matches ${selector}`);
  const source = readFileSync(path.resolve(import.meta.dirname, "../style/print.css"), "utf-8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*@media print \{/, "");
  let value: string | undefined;
  for (const [, selectors, body] of source.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!matches(element, selectors)) continue;
    for (const declaration of body.split(";")) {
      const colon = declaration.indexOf(":");
      if (declaration.slice(0, colon).trim() !== property) continue;
      value = declaration
        .slice(colon + 1)
        .replace("!important", "")
        .trim();
    }
  }
  return value;
}

describe("the print stylesheet", () => {
  beforeEach(() => {
    document.body.innerHTML = `
      <div class="app-container">
        <div class="left-sidebar"><span class="row">notes.md</span></div>
        <div class="main-area">
          <div class="header"></div>
          <div class="any-wrapper">
            <div class="another-wrapper">
              <div class="margin-trace"></div>
              <div class="content">
                <div style="zoom: 1.5">
                  <div class="markdown-viewer">
                    <article class="markdown-body"><p>Text</p><pre><code>code</code></pre></article>
                  </div>
                </div>
              </div>
              <nav class="contents-gutter"></nav>
            </div>
          </div>
        </div>
      </div>`;
  });

  test("prints the document however many boxes the app wraps it in", () => {
    for (let at = document.querySelector("article p"); at; at = at.parentElement) {
      at.id = "at";
      expect(printed("#at", "display"), at.className || at.tagName).not.toBe("none");
      at.removeAttribute("id");
    }
  });

  test("prints the whole of a document with a class of the app's own in it", () => {
    document
      .querySelector("article p")
      ?.insertAdjacentHTML(
        "afterend",
        `<div class="app-container"><div class="content">HTML</div><p class="beside">Text</p></div>`,
      );
    expect(printed("article p", "display")).toBeUndefined();
    expect(printed("article .beside", "display")).toBeUndefined();
  });

  test("lets every box around the document grow to its full height", () => {
    for (const box of [
      ".app-container",
      ".main-area",
      ".any-wrapper",
      ".another-wrapper",
      ".content",
    ]) {
      expect(printed(box, "display"), box).toBe("block");
      expect(printed(box, "height"), box).toBe("auto");
      expect(printed(box, "overflow"), box).toBe("visible");
    }
  });

  test("leaves out everything beside the document", () => {
    for (const chrome of [".left-sidebar", ".header", ".margin-trace", ".contents-gutter"]) {
      expect(printed(chrome, "display"), chrome).toBe("none");
    }
  });

  test("wraps a line of code too long for the page", () => {
    expect(printed("pre > code", "white-space")).toBe("pre-wrap");
  });

  test("paints a printed page white", () => {
    expect(printed(".markdown-body", "background")).toBe("#ffffff");
  });

  test("scales a tall picture down to a sheet of paper", () => {
    document.querySelector("article")?.insertAdjacentHTML("beforeend", `<img id="tall" />`);
    expect(printed("#tall", "max-height")).toBe("240mm");
  });

  test("leaves a tall picture its size in an exported PDF, which has no sheet to fit", () => {
    document.documentElement.setAttribute("data-arto-pdf", "");
    document.querySelector("article")?.insertAdjacentHTML("beforeend", `<img id="tall" />`);
    expect(printed("#tall", "max-height")).toBeUndefined();
    document.documentElement.removeAttribute("data-arto-pdf");
  });

  test("leaves the ground of an exported PDF to the reader's theme", () => {
    document.documentElement.setAttribute("data-arto-pdf", "");
    expect(printed("html", "background")).toBe("var(--bg-color)");
    expect(printed(".markdown-body", "background")).toBe("transparent");
    expect(printed(".markdown-body", "color")).toBe("var(--text-color)");
    document.documentElement.removeAttribute("data-arto-pdf");
  });

  test("prints a tinted light theme on white, and exports it as it is read", () => {
    const root = document.documentElement;
    root.setAttribute("data-theme", "light_gruvbox");
    expect(printed("html", "--bgColor-default")).toBe("#ffffff");

    root.setAttribute("data-arto-pdf", "");
    expect(printed("html", "--bgColor-default")).toBeUndefined();

    root.removeAttribute("data-arto-pdf");
    root.removeAttribute("data-theme");
  });
});
