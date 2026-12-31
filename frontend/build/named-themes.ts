import fs from "fs";
import path from "path";

/**
 * The themes that are not GitHub's: a block of Primer tokens for each palette
 * in `frontend/themes/`, keyed by `data-theme` as the renderer's own blocks
 * are, so every stylesheet that reads those tokens paints with them.
 */

const THEMES_DIR = path.resolve(import.meta.dirname, "../themes");
const PRIMER_THEMES = path.resolve(
  import.meta.dirname,
  "../node_modules/@arto-app/markdown/style/generated/primer-themes.css",
);

/**
 * WCAG 2 AA for text (4.5), and AAA (7) for the text a document is mostly made
 * of, each with room for a colour being rounded to eight bits.
 */
const LEGIBLE = 4.6;
const LEGIBLE_AT_LENGTH = 7.1;

/** How strongly `variables.css` lays a highlight's colour behind the text. */
const HIGHLIGHT_STRENGTH = 0.45;
const LINK_THROUGH_HIGHLIGHT = 2.6;

export interface Palette {
  /** The terminal's sixteen: eight hues, then their bright variants. */
  colours: string[];
  background: string;
  foreground: string;
}

/** Read a palette in Ghostty's theme format; `name` is the theme's `data-theme`. */
export function parsePalette(name: string, text: string): Palette {
  const values = new Map<string, string>();
  for (const [, key, value] of text.matchAll(
    /^\s*(palette = \d+|[\w-]+)\s*=\s*(#[0-9a-f]{6})\s*$/gim,
  )) {
    values.set(key.replace(" = ", " "), value);
  }
  const colour = (key: string): string => {
    const value = values.get(key);
    if (value === undefined) throw new Error(`theme ${name} has no colour for ${key}`);
    return value;
  };

  const palette = {
    colours: Array.from({ length: 16 }, (_, index) => colour(`palette ${index}`)),
    background: colour("background"),
    foreground: colour("foreground"),
  };
  // Whether a theme is dark is read off its name everywhere, by the renderer
  // too, so a palette under the wrong name would be painted inside out.
  if (isDark(palette) !== name.startsWith("dark_") || !/^(dark|light)_/.test(name)) {
    throw new Error(
      `theme ${name} is ${isDark(palette) ? "dark" : "light"}, and its name has to start with that`,
    );
  }
  return palette;
}

/** The stylesheet of every palette in `frontend/themes/`. */
export function namedThemesCss(): string {
  const [lightMarks, darkMarks] = [githubMarks("light"), githubMarks("dark")];
  const names = fs
    .readdirSync(THEMES_DIR, { withFileTypes: true })
    .filter((entry) => entry.isFile() && /^(dark|light)_\w+$/.test(entry.name))
    .map((entry) => entry.name)
    .sort();
  const blocks = names.map((name) => {
    const palette = parsePalette(name, fs.readFileSync(path.join(THEMES_DIR, name), "utf-8"));
    const { tokens, selection } = paintWith(palette, isDark(palette) ? darkMarks : lightMarks);
    const declarations = Object.entries(tokens)
      .map(([token, value]) => `  ${token}: ${value};\n`)
      .join("");
    return (
      `[data-theme="${name}"] {\n${declarations}}\n` +
      `[data-theme="${name}"] ::selection {\n  background-color: ${selection};\n}\n`
    );
  });
  return `/* Generated from frontend/themes/ by frontend/build/named-themes.ts. */\n${blocks.join("")}`;
}

/** The colours GitHub's `theme` tells kinds of data apart by, which marks are drawn in. */
function githubMarks(theme: string): Record<string, string> {
  const css = fs.readFileSync(PRIMER_THEMES, "utf-8");
  const block = css.split(`[data-theme="${theme}"] {`)[1]?.split("\n}")[0] ?? "";
  const marks = [...block.matchAll(/(--data-\w+-color-emphasis):\s*(#[0-9a-f]{6});/gi)];
  if (marks.length === 0) throw new Error(`no data colours for ${theme} in ${PRIMER_THEMES}`);
  return Object.fromEntries(marks.map(([, token, colour]) => [token, colour]));
}

interface Paint {
  tokens: Record<string, string>;
  /** The ground of selected text. */
  selection: string;
}

function paintWith(palette: Palette, marks: Record<string, string>): Paint {
  const { background: page, foreground, colours } = palette;
  const dark = isDark(palette);
  /** Away from the background: where a colour goes to be read more easily. */
  const away = dark ? "#ffffff" : "#000000";

  const strongText = legible(foreground, [page], away, LEGIBLE_AT_LENGTH);
  const toward = (share: number) => mix(page, strongText, share);

  const block = toward(0.05);
  const chrome = dark ? mix(page, "#000000", 0.2) : toward(0.04);
  const inlineCode = 0.1;
  const hovered = toward(0.08);
  const active = toward(0.13);
  const grounds = [page, block, chrome, toward(inlineCode), hovered];

  const text = legible(strongText, [...grounds, active], away, LEGIBLE);
  // Code is set on fewer grounds than the interface's words, so its colours are
  // held to those alone and stay closer to the palette.
  const codeGrounds = [page, block];
  const ink = (colour: string, on = grounds) => legible(colour, on, away, LEGIBLE);
  /**
   * A hue of the palette as ink. Some light palettes keep their readable
   * colours in the bright half, so that one is taken when the first cannot be
   * read as it is; a colour is bent only when neither can.
   */
  const hue = (index: number, on = grounds) => {
    const [normal, bright] = [colours[index], colours[index + 8]];
    const least = (colour: string) => Math.min(...on.map((ground) => contrast(colour, ground)));
    return ink(least(normal) >= LEGIBLE || least(normal) >= least(bright) ? normal : bright, on);
  };

  const [red, green, yellow, blue, magenta] = [1, 2, 3, 4, 5].map((index) => hue(index));
  const orange = ink(mix(yellow, red, 0.5));
  const pink = ink(mix(magenta, red, 0.5));
  const muted = ink(mix(text, page, 0.3));
  const border = toward(0.2);

  /** Faint enough to read the document's text, and a link in it, through as a highlight. */
  const highlight = (colour: string) => {
    let faint = colour;
    for (let share = 0; share < 1; share += 0.02) {
      faint = mix(colour, page, share);
      const seen = [page, block].map((on) => mix(on, faint, HIGHLIGHT_STRENGTH));
      if (
        seen.every(
          (wash) =>
            contrast(text, wash) >= LEGIBLE && contrast(blue, wash) >= LINK_THROUGH_HIGHLIGHT,
        )
      ) {
        break;
      }
    }
    return faint;
  };
  /** A changed line's ground, and its text. */
  const changed = (colour: string) => {
    const ground = mix(page, colour, 0.15);
    return { ground, text: legible(colour, [ground], away, LEGIBLE) };
  };
  const inserted = changed(green);
  const deleted = changed(red);

  const fills = { accent: blue, success: green, attention: yellow, danger: red, done: magenta };
  const syntax: Record<string, string> = {
    comment: ink(colours[8], codeGrounds),
    constant: hue(3, codeGrounds),
    entity: hue(4, codeGrounds),
    "entity-tag": hue(1, codeGrounds),
    keyword: hue(5, codeGrounds),
    string: hue(2, codeGrounds),
    variable: hue(6, codeGrounds),
    "storage-modifier-import": text,
    "markup-heading": hue(4, codeGrounds),
    "markup-list": hue(3, codeGrounds),
    "markup-bold": text,
    "markup-italic": text,
    "markup-inserted-text": inserted.text,
    "markup-inserted-bg": inserted.ground,
    "markup-deleted-text": deleted.text,
    "markup-deleted-bg": deleted.ground,
  };
  // The ring is the edge of a floating surface, and its shadow is Primer's.
  const shade = dark ? "#01040966" : "#25292e1f";

  const tokens = {
    "--bgColor-default": page,
    "--bgColor-muted": block,
    "--bgColor-inset": chrome,
    "--bgColor-neutral-muted": alpha(text, inlineCode),
    "--bgColor-success-muted": alpha(green, 0.15),
    "--bgColor-danger-muted": alpha(red, 0.15),
    "--control-bgColor-rest": toward(0.04),
    "--control-bgColor-hover": hovered,
    "--control-bgColor-active": active,
    "--borderColor-default": border,
    "--borderColor-muted": alpha(border, 0.7),
    "--borderColor-emphasis": toward(0.45),

    "--fgColor-default": text,
    "--fgColor-muted": muted,
    "--fgColor-accent": blue,
    "--fgColor-success": green,
    "--fgColor-attention": yellow,
    "--fgColor-danger": red,
    "--fgColor-done": magenta,
    "--fgColor-severe": orange,
    "--fgColor-sponsors": pink,
    // A fill is the hue's ink, which can be read against the page and so has
    // the page's own colour for its text. White would not do: most dark
    // palettes are pastels.
    "--fgColor-onEmphasis": page,
    ...Object.fromEntries(
      Object.entries(fills).flatMap(([role, colour]) => [
        [`--bgColor-${role}-emphasis`, colour],
        [`--borderColor-${role}-emphasis`, colour],
      ]),
    ),
    "--focus-outline-color": blue,

    // The reader tells marks apart by colour, and a palette may hold two hues
    // too close for that, so these are GitHub's own, faded into the page.
    ...Object.fromEntries(
      Object.entries(marks).map(([token, colour]) => [token, highlight(colour)]),
    ),

    ...Object.fromEntries(
      Object.entries(syntax).map(([role, colour]) => [
        `--color-prettylights-syntax-${role}`,
        colour,
      ]),
    ),

    "--shadow-floating-small": `0 0 0 1px ${border}, 0 6px 12px -3px ${shade}, 0 6px 18px 0 ${shade}`,
    "--shadow-floating-medium": `0 0 0 1px ${border}, 0 8px 16px -4px ${shade}, 0 4px 32px -4px ${shade}, 0 24px 48px -12px ${shade}`,
  };
  // Translucent, because WebKit thins an opaque colour by a rule of its own.
  return { tokens, selection: alpha(highlight(blue), HIGHLIGHT_STRENGTH) };
}

function isDark({ background, foreground }: Palette): boolean {
  return luminance(background) < luminance(foreground);
}

/** `colour`, moved toward `away` only as far as it takes to be read on `grounds`. */
function legible(colour: string, grounds: string[], away: string, least: number): string {
  let moved = colour;
  for (let share = 0; share <= 1; share += 0.02) {
    moved = mix(colour, away, share);
    if (grounds.every((ground) => contrast(moved, ground) >= least)) break;
  }
  return moved;
}

function channels(colour: string): number[] {
  return [1, 3, 5].map((at) => Number.parseInt(colour.slice(at, at + 2), 16));
}

function luminance(colour: string): number {
  const [red, green, blue] = channels(colour).map((channel) => {
    const share = channel / 255;
    return share <= 0.04045 ? share / 12.92 : ((share + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

function contrast(a: string, b: string): number {
  const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (high + 0.05) / (low + 0.05);
}

function hex(channel: number): string {
  return Math.round(channel).toString(16).padStart(2, "0");
}

function mix(from: string, to: string, share: number): string {
  const target = channels(to);
  return `#${channels(from)
    .map((channel, index) => hex(channel + (target[index] - channel) * share))
    .join("")}`;
}

function alpha(colour: string, share: number): string {
  return `${colour}${hex(share * 255)}`;
}
