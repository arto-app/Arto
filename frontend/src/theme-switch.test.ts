import { afterEach, describe, expect, test } from "vitest";

import { beginPdf, endPdf } from "./theme-switch";

const root = document.documentElement;

describe("exporting a PDF", () => {
  afterEach(() => {
    endPdf();
    root.removeAttribute("data-theme");
    document.body.removeAttribute("style");
  });

  test("keeps the reader's theme and reports the colour behind the page", async () => {
    root.setAttribute("data-theme", "dark");
    document.body.style.backgroundColor = "rgb(13, 17, 23)";

    expect(await beginPdf()).toEqual([13, 17, 23]);
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect(root.hasAttribute("data-arto-pdf")).toBe(true);
  });

  test("leaves the next print to the print dialog's own look", async () => {
    await beginPdf();
    endPdf();
    expect(root.hasAttribute("data-arto-pdf")).toBe(false);
  });

  test("reports white where the page has no colour of its own", async () => {
    expect(await beginPdf()).toEqual([255, 255, 255]);
  });
});
