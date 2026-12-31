import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { describe, test, expect } from "vitest";

import { namedThemesCss } from "../build/named-themes";
import { isDarkTheme } from "@arto-app/markdown/theme";

const repository = path.resolve(import.meta.dirname, "../..");

/** The theme names the app can put in `data-theme`, read from the enum. */
function themesTheAppCanAskFor(): string[] {
  const source = readFileSync(
    path.join(repository, "crates/arto-config/src/color_theme.rs"),
    "utf-8",
  );
  const names = source.match(/Self::\w+ => "([a-z_]+)"/g)?.map((line) => line.split('"')[1]);
  expect(names, "no theme names found in color_theme.rs").toBeTruthy();
  return names as string[];
}

function githubStylesheet(): string {
  const file = createRequire(import.meta.url).resolve(
    "@arto-app/markdown/style/generated/primer-themes.css",
  );
  return readFileSync(file, { encoding: "utf-8" });
}

/** The theme names a stylesheet has tokens for. */
function themesPaintedBy(css: string): string[] {
  return [...css.matchAll(/\[data-theme="(\w+)"\]/g)].map((match) => match[1]);
}

describe("theme names", () => {
  // The two sides are derived independently — the enum by hand, the
  // stylesheets from whatever @primer/primitives ships and from the palettes
  // in `frontend/themes/` — and nothing fails when they drift. What the user
  // would see is an app painted in no colours at all, so the drift is caught
  // here instead.
  test("every theme the app can ask for has tokens in the stylesheet", () => {
    const painted = [...themesPaintedBy(githubStylesheet()), ...themesPaintedBy(namedThemesCss())];
    for (const theme of themesTheAppCanAskFor()) {
      expect(painted, `no token block for "${theme}"`).toContain(theme);
    }
  });

  test("every palette in the themes folder can be asked for", () => {
    const offered = themesTheAppCanAskFor();
    for (const theme of themesPaintedBy(namedThemesCss())) {
      expect(offered, `"${theme}" is not in color_theme.rs`).toContain(theme);
    }
  });

  // The theme is named on the root element, so a fallback written as a bare
  // `:root` matches that same element at the same specificity as the theme's
  // own block — and the blocks sorting after it silently win. That is a dark
  // theme that stays light, with nothing failing anywhere.
  test("the fallback cannot outrank the theme actually named", () => {
    const css = githubStylesheet();
    expect(css).toContain(":root:not([data-theme])");
    expect(css, "a bare `:root` selector competes with every theme block").not.toMatch(
      /^:root\s*[,{]/m,
    );
  });

  test("darkness is read off the name", () => {
    expect(isDarkTheme("dark_dimmed")).toBe(true);
    expect(isDarkTheme("dark_nord")).toBe(true);
    expect(isDarkTheme("light_dawnfox")).toBe(false);
    expect(isDarkTheme("light_high_contrast")).toBe(false);
  });
});
