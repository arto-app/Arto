import { beforeEach, describe, expect, test } from "vitest";

import { reloadUserStylesheet } from "./user-stylesheet";

function links(): HTMLLinkElement[] {
  return [...document.head.querySelectorAll<HTMLLinkElement>("link#arto-custom-css")];
}

function order(): string[] {
  return [...document.head.children].map((child) => child.id);
}

describe("user stylesheet", () => {
  beforeEach(() => {
    // Without `rel`, so that nothing is fetched and each test says when a
    // link has loaded.
    document.head.innerHTML = `
      <link id="app" href="artoasset://localhost/assets/main.css">
      <link id="arto-custom-css" href="artoasset://localhost/custom.css?r=0">
      <meta id="rest">`;
  });

  test("the page keeps the old stylesheet until the new one has loaded", () => {
    const [old] = links();

    reloadUserStylesheet(1);

    const [first, next] = links();
    expect(first).toBe(old);
    expect(next?.href).not.toBe(old?.href);
    expect(next?.href).toBe("artoasset://localhost/custom.css?r=1");
  });

  test("a loaded stylesheet takes the old one's place", () => {
    reloadUserStylesheet(1);
    const next = links()[1]!;

    next.dispatchEvent(new Event("load"));

    expect(links()).toEqual([next]);
    expect(order()).toEqual(["app", "arto-custom-css", "rest"]);
  });

  test("a stylesheet that fails to load still replaces the old one", () => {
    reloadUserStylesheet(1);
    const next = links()[1]!;

    next.dispatchEvent(new Event("error"));

    expect(links()).toEqual([next]);
  });

  test("reloads that overlap end with the newest alone, whichever loads first", () => {
    let revision = 0;
    for (const newestFirst of [false, true]) {
      reloadUserStylesheet(++revision);
      reloadUserStylesheet(++revision);
      const all = links();
      const older = all[all.length - 2]!;
      const newest = all[all.length - 1]!;

      for (const link of newestFirst ? [newest, older] : [older, newest]) {
        link.dispatchEvent(new Event("load"));
      }

      expect(links()).toEqual([newest]);
      expect(order()).toEqual(["app", "arto-custom-css", "rest"]);
    }
  });

  test("the revision the page opened with is not asked for again", () => {
    const [old] = links();

    reloadUserStylesheet(0);

    expect(links()).toEqual([old]);
  });

  test("a revision the page missed while opening is asked for", () => {
    reloadUserStylesheet(2);

    expect(links().map((link) => link.href)).toEqual([
      "artoasset://localhost/custom.css?r=0",
      "artoasset://localhost/custom.css?r=2",
    ]);
  });

  test("a page without the link is left alone", () => {
    document.head.innerHTML = "";

    reloadUserStylesheet(1);

    expect(document.head.children).toHaveLength(0);
  });
});
