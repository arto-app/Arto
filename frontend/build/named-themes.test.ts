import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { describe, expect, test } from "vitest";

import { namedThemesCss, parsePalette } from "./named-themes";

const frontend = path.resolve(import.meta.dirname, "..");
const renderer = path.join(frontend, "node_modules/@arto-app/markdown");

type Rgb = [number, number, number];
type Tokens = Record<string, string>;

function blocks(css: string): Record<string, Tokens> {
  return Object.fromEntries(
    [...css.matchAll(/\[data-theme="(\w+)"\]\s*\{([^}]*)\}/g)].map(([, name, body]) => [
      name,
      Object.fromEntries(
        [...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map(([, token, value]) => [token, value]),
      ),
    ]),
  );
}

const themes = blocks(namedThemesCss());
const github = blocks(
  readFileSync(path.join(renderer, "style/generated/primer-themes.css"), "utf-8"),
);

/** `token` painted over `ground` at `strength`, resolved to what is seen. */
function paint(tokens: Tokens, token: string, ground: Rgb = [0, 0, 0], strength = 1): Rgb {
  const value = tokens[token];
  const reference = /^var\((--[\w-]+)\)$/.exec(value ?? "");
  if (reference) return paint(tokens, reference[1], ground, strength);
  const hex = /^#([0-9a-f]{6})([0-9a-f]{2})?$/i.exec(value ?? "");
  if (!hex) throw new Error(`${token} is not a colour: ${value}`);
  const alpha = (hex[2] ? Number.parseInt(hex[2], 16) / 255 : 1) * strength;
  return ground.map((under, index) => {
    const over = Number.parseInt(hex[1].slice(index * 2, index * 2 + 2), 16);
    return over * alpha + under * (1 - alpha);
  }) as Rgb;
}

/** WCAG 2 contrast, written from its definition rather than shared with the code. */
function contrast(a: Rgb, b: Rgb): number {
  const [low, high] = [a, b]
    .map((colour) => {
      const [red, green, blue] = colour.map((channel) => {
        const share = channel / 255;
        return share <= 0.04045 ? share / 12.92 : ((share + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    })
    .sort((x, y) => x - y);
  return (high + 0.05) / (low + 0.05);
}

function grounds(tokens: Tokens) {
  const page = paint(tokens, "--bgColor-default");
  return {
    page,
    block: paint(tokens, "--bgColor-muted", page),
    chrome: paint(tokens, "--bgColor-inset", page),
    inlineCode: paint(tokens, "--bgColor-neutral-muted", page),
    hovered: paint(tokens, "--control-bgColor-hover", page),
    active: paint(tokens, "--control-bgColor-active", page),
  };
}

const AA = 4.5;
const AAA = 7;
const INKS = ["accent", "success", "attention", "danger", "done", "severe", "sponsors"];
const EMPHASES = ["accent", "success", "attention", "danger", "done"];
const HUES = ["lemon", "green", "blue", "pink", "orange", "purple"];
const MARKS = ["green", "blue", "pink", "orange", "purple"];

/** Every custom property a stylesheet or script asks for. */
function tokensRead(): Set<string> {
  const files = [path.join(frontend, "node_modules/@primer/css/dist/markdown.css")];
  for (const folder of [
    path.join(frontend, "style"),
    path.join(frontend, "src"),
    path.join(renderer, "style"),
    path.join(renderer, "src"),
  ]) {
    for (const file of readdirSync(folder, { recursive: true, encoding: "utf-8" })) {
      if (/\.(css|ts)$/.test(file) && !file.includes("generated")) {
        files.push(path.join(folder, file));
      }
    }
  }
  return new Set(
    files.flatMap((file) =>
      [...readFileSync(file, "utf-8").matchAll(/var\(\s*(--[\w-]+)/g)].map((match) => match[1]),
    ),
  );
}

describe("a palette file", () => {
  const complete = [
    ...Array.from({ length: 16 }, (_, index) => `palette = ${index}=#0000${index + 10}`),
    "background = #101010",
    "foreground = #EFEFEF",
    "cursor-color = #ffffff",
  ];

  test("gives the sixteen colours, the background and the foreground", () => {
    const palette = parsePalette("dark_x", complete.join("\n"));
    expect(palette.colours).toHaveLength(16);
    expect(palette.colours[3]).toBe("#000013");
    expect(palette.background).toBe("#101010");
    expect(palette.foreground).toBe("#EFEFEF");
  });

  test("is refused when a colour is missing", () => {
    const withoutBlue = complete.filter((line) => !line.startsWith("palette = 4="));
    expect(() => parsePalette("dark_x", withoutBlue.join("\n"))).toThrow(/dark_x.*palette 4/);
    expect(() => parsePalette("dark_x", complete.slice(0, 16).join("\n"))).toThrow(/background/);
  });

  // Everything that asks whether a theme is dark, in the renderer too, asks
  // its name.
  test("is refused when its name and its background disagree about darkness", () => {
    expect(() => parsePalette("light_x", complete.join("\n"))).toThrow(/light_x/);
  });
});

describe("the named themes", () => {
  test("leave GitHub's own themes alone", () => {
    expect(Object.keys(themes)).not.toHaveLength(0);
    expect(Object.keys(themes).filter((name) => name in github)).toEqual([]);
  });

  test("set every theme token the stylesheets read", () => {
    const read = [...tokensRead()].filter((token) => token in github.dark);
    expect(read.length).toBeGreaterThan(40);
    for (const [name, tokens] of Object.entries(themes)) {
      expect(
        read.filter((token) => !(token in tokens)),
        name,
      ).toEqual([]);
    }
  });
});

describe.each(Object.entries(themes))("%s", (name, tokens) => {
  const on = grounds(tokens);

  /** Fails naming every pair under `least`, not just the first. */
  function legible(pairs: [string, Rgb, Rgb][], least: number) {
    const short = pairs
      .map(([what, ink, ground]) => [what, contrast(ink, ground)] as const)
      .filter(([, ratio]) => ratio < least)
      .map(([what, ratio]) => `${what} ${ratio.toFixed(2)}`);
    expect(short, name).toEqual([]);
  }

  test("keeps the background its palette has", () => {
    const file = readFileSync(path.join(frontend, "themes", name), "utf-8");
    const background = /^background = (#\w{6})$/m.exec(file)?.[1];
    expect(tokens["--bgColor-default"].toLowerCase()).toBe(background?.toLowerCase());
  });

  test("sets the document's text for long reading", () => {
    legible([["text", paint(tokens, "--fgColor-default"), on.page]], AAA);
  });

  test("keeps text legible on every ground it is set on", () => {
    legible(
      Object.entries(on).map(([ground, colour]) => [
        `text on ${ground}`,
        paint(tokens, "--fgColor-default"),
        colour,
      ]),
      AA,
    );
    const { active: _, ...resting } = on;
    legible(
      ["muted", ...INKS].flatMap((ink) =>
        Object.entries(resting).map(([ground, colour]): [string, Rgb, Rgb] => [
          `${ink} on ${ground}`,
          paint(tokens, `--fgColor-${ink}`),
          colour,
        ]),
      ),
      AA,
    );
  });

  test("keeps text legible on a filled control", () => {
    legible(
      EMPHASES.map((fill) => [
        fill,
        paint(tokens, "--fgColor-onEmphasis"),
        paint(tokens, `--bgColor-${fill}-emphasis`),
      ]),
      AA,
    );
  });

  test("keeps code legible on the block it is set on", () => {
    const syntax = Object.keys(tokens).filter(
      (token) =>
        token.startsWith("--color-prettylights-syntax-") &&
        !/(-bg|inserted-text|deleted-text)$/.test(token),
    );
    expect(syntax.length).toBeGreaterThan(8);
    legible(
      syntax.map((token) => [token, paint(tokens, token), on.block]),
      AA,
    );
    legible(
      ["inserted", "deleted"].map((kind) => [
        kind,
        paint(tokens, `--color-prettylights-syntax-markup-${kind}-text`),
        paint(tokens, `--color-prettylights-syntax-markup-${kind}-bg`, on.block),
      ]),
      AA,
    );
  });

  // `variables.css` lays every highlight behind the text at 45%.
  test("keeps text legible through a highlight, and the highlight visible", () => {
    const washed = HUES.flatMap((hue) =>
      [on.page, on.block].map(
        (ground) => [hue, paint(tokens, `--data-${hue}-color-emphasis`, ground, 0.45)] as const,
      ),
    );
    legible(
      washed.map(([hue, wash]) => [hue, paint(tokens, "--fgColor-default"), wash]),
      AA,
    );
    legible(
      HUES.map((hue) => [
        `${hue} wash`,
        paint(tokens, `--data-${hue}-color-emphasis`, on.page, 0.45),
        on.page,
      ]),
      1.25,
    );
    // No worse than a link through a highlight in GitHub's own themes.
    legible(
      washed.map(([hue, wash]) => [`link on ${hue}`, paint(tokens, "--fgColor-accent"), wash]),
      2.5,
    );
  });

  // Left to the system, a selection is one blue under every palette's text.
  test("keeps text legible while it is selected, and the selection visible", () => {
    const rule = new RegExp(
      `\\[data-theme="${name}"\\] ::selection \\{\\s*background-color: (#\\w{8});`,
    ).exec(namedThemesCss());
    const selected = (ground: Rgb) => paint({ selection: rule?.[1] ?? "" }, "selection", ground);
    legible(
      [on.page, on.block].map((ground) => [
        "selected text",
        paint(tokens, "--fgColor-default"),
        selected(ground),
      ]),
      AA,
    );
    legible([["selection", selected(on.page), on.page]], 1.25);
  });

  test("gives each mark a colour of its own", () => {
    const seen = MARKS.map((hue) => paint(tokens, `--data-${hue}-color-emphasis`));
    for (const [index, colour] of seen.entries()) {
      for (const [offset, other] of seen.slice(index + 1).entries()) {
        const distance = Math.hypot(...colour.map((channel, at) => channel - other[at]));
        expect(distance, `${MARKS[index]} and ${MARKS[index + 1 + offset]}`).toBeGreaterThan(24);
      }
    }
  });

  test("draws the lines of a table and the steps of a surface", () => {
    legible([["border", paint(tokens, "--borderColor-default", on.page), on.page]], 1.35);
    legible([["hovered row", on.hovered, on.page]], 1.08);
    legible([["active row", on.active, on.hovered]], 1.04);
  });
});
