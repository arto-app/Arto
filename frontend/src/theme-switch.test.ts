import { afterEach, beforeEach, describe, expect, test } from "vitest";

import { beginPdf, endPdf } from "./theme-switch";

const root = document.documentElement;
const END = "arto-pdf-end:1";

describe("exporting a PDF", () => {
  beforeEach(() => {
    document.body.innerHTML = `
      <div class="content"><div class="markdown-viewer">
        <article class="markdown-body" style="max-width: 720px"></article>
      </div></div>`;
  });

  afterEach(() => {
    endPdf();
    root.removeAttribute("data-theme");
    document.body.removeAttribute("style");
  });

  test("keeps the reader's theme and reports the colour behind the page", async () => {
    root.setAttribute("data-theme", "dark");
    document.body.style.backgroundColor = "rgb(13, 17, 23)";

    expect((await beginPdf(END)).ground).toEqual([13, 17, 23]);
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect(root.hasAttribute("data-arto-pdf")).toBe(true);
  });

  test("leaves the next print to the print dialog's own look", async () => {
    await beginPdf(END);
    endPdf();
    expect(root.hasAttribute("data-arto-pdf")).toBe(false);
  });

  test("reports white where the page has no colour of its own", async () => {
    expect((await beginPdf(END)).ground).toEqual([255, 255, 255]);
  });

  test("is as wide as the text is set, however wide the window is", async () => {
    const article = document.querySelector("article")!;
    Object.defineProperty(article, "clientWidth", { value: 400 });

    expect((await beginPdf(END)).column).toBe(720);
  });

  test("is as wide as the document is drawn where the text has no width of its own", async () => {
    const article = document.querySelector("article")!;
    article.style.maxWidth = "none";
    Object.defineProperty(article, "clientWidth", { value: 1300 });

    expect((await beginPdf(END)).column).toBe(1300);
  });

  test("marks where the document ends, for as long as it is being written", async () => {
    await beginPdf(END);
    expect(document.body.lastElementChild?.getAttribute("href")).toBe(END);

    endPdf();
    expect(document.querySelector(`[href="${END}"]`)).toBeNull();
  });

  test("leaves a link of the document's own alone, whatever it points to", async () => {
    document.querySelector("article")!.innerHTML = `<a href="${END}">Text</a>`;
    await beginPdf(END);
    endPdf();
    expect(document.querySelectorAll(`[href="${END}"]`)).toHaveLength(1);
    expect(document.querySelector("article")!.textContent).toBe("Text");
  });

  test("is as wide as the document, not as an answer open in the header", async () => {
    document.body.insertAdjacentHTML(
      "afterbegin",
      `<div class="markdown-body" style="max-width: 300px"></div>`,
    );
    expect((await beginPdf(END)).column).toBe(720);
  });

  test("has nothing to write without a document", async () => {
    document.body.innerHTML = "";
    await expect(beginPdf(END)).rejects.toThrow();
    expect(root.hasAttribute("data-arto-pdf")).toBe(false);
  });
});
