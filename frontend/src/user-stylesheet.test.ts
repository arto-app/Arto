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

    reloadUserStylesheet();

    const [first, next] = links();
    expect(first).toBe(old);
    expect(next?.href).not.toBe(old?.href);
    expect(next?.href).toContain("artoasset://localhost/custom.css?r=");
  });

  test("a loaded stylesheet takes the old one's place", () => {
    reloadUserStylesheet();
    const next = links()[1]!;

    next.dispatchEvent(new Event("load"));

    expect(links()).toEqual([next]);
    expect(order()).toEqual(["app", "arto-custom-css", "rest"]);
  });

  test("a stylesheet that fails to load still replaces the old one", () => {
    reloadUserStylesheet();
    const next = links()[1]!;

    next.dispatchEvent(new Event("error"));

    expect(links()).toEqual([next]);
  });

  test("reloads that overlap end with the newest alone, whichever loads first", () => {
    for (const newestFirst of [false, true]) {
      reloadUserStylesheet();
      reloadUserStylesheet();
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

  test("a page without the link is left alone", () => {
    document.head.innerHTML = "";

    reloadUserStylesheet();

    expect(document.head.children).toHaveLength(0);
  });
});
