# Configuration

Preferences live in `config.json` in the app config directory:

| Platform | Location |
| --- | --- |
| macOS | `~/Library/Application Support/arto/config.json` |
| Linux | `~/.config/arto/config.json` (or `$XDG_CONFIG_HOME/arto/`) |
| Windows | `%APPDATA%\arto\config.json` |

The Preferences window writes this file, and it can be edited by hand as
well: Arto reads it again when it is saved, so a change takes effect without
a restart. Keybindings are kept apart, in `keys.toml` next to it — see
[Keybindings](./keybindings.md).

A save never leaves half a file behind. When `config.json` or
`keys.toml` is a symlink — kept in a dotfiles repository and linked into
place — the file it points to is the one written, its permissions are kept,
and the link stays a link.

A path in it — `directory.defaultDirectory`, a lens's `program` — may start
with `~`, which stands for the home directory, so the same file names the
same folder on machines whose home directories differ. The path is kept as
written: Preferences shows it with the `~` and saves it back the same way.

Every section may be left out and takes its defaults. Most keys inside a
section may be left out too; the few a section must have once it is written
are the ones the [schema](#editor-support) marks as required.

Without a `config.json`, Arto uses the defaults. A file that cannot be read
or parsed — a typo, a missing required key, a value of the wrong type — is
not read at all, and nothing in it applies: at launch Arto starts with the defaults, for `config.json` and `keys.toml`
alike, and while it runs it keeps the configuration it had until the file is
saved again in a shape it can read.

| Key | What it holds |
| --- | --- |
| `language` | The language of Arto's own words — [Interface language](#interface-language) |
| `fileOpen` | Which window a file handed to Arto opens in — [Opening files](#opening-files) |
| `directory` | Where the file explorer starts — [Opening files](#opening-files) |
| `theme` | Light, dark and which colour themes — [Theme](#theme) |
| `markdown` | What the renderer reads out of the Markdown — [Markdown](#markdown) |
| `typography` | How the text is set — [Typography](#typography) |
| `reading` | Reading time and the marks of what changed — [Reading](#reading) |
| `sidebar` | The panel and the margin trace — [Panel](#panel) |
| `windowPosition`, `windowSize`, `zoom` | Where a window opens, how large, at what zoom — [Windows](#windows) |
| `lenses` | What a document can be looked at through — [Lenses](./lenses.md) |
| `builtin` | Where the Built-in lenses run their models — [Built-in lenses](#built-in-lenses) |
| `mounts` | Sources of documents other than the disk — [Mounts](#mounts) |

## Startup and new windows

Several sections decide a value the same way, with two keys beside the
default they hold:

| Key | Values |
| --- | --- |
| `onStartup` | `default` — the section's default; `last_closed` — what the last window closed had |
| `onNewWindow` | `default` — the section's default; `last_focused` — what the window you were in has |

```mermaid
flowchart LR
    W{Which window?} -- no other window is open --> S{onStartup}
    W -- another window is open --> N{onNewWindow}
    S -- default --> D[The section's default]
    S -- last_closed --> C[The last window closed]
    N -- default --> D
    N -- last_focused --> F[The window you were in]
```

`onStartup` answers for a window opened while no other is — at launch, or
once every window has been closed — and `onNewWindow` for one opened beside
another. Both default to `default`.

## Interface language

`language` is `auto`, `en` or `ja`. `auto` follows the system and falls back
to English when Arto has no translation for the system's language. Only
Arto's own words change — menus, preferences, messages; documents are never
translated. The change takes effect after a restart, which the Appearance
pane offers.

## Opening files

`fileOpen` says which window a file handed to Arto — from the command line,
the Finder or Explorer — opens in:

| Value | Opens in |
| --- | --- |
| `last_focused` *(default)* | The last focused visible window |
| `current_screen` | A visible window on the screen the cursor is on, on macOS; elsewhere, a new window on that screen |
| `new_window` | Always a new window |

`arto --open` overrides it for one command; see [CLI usage](./cli.md).

`directory` says what the file explorer holds besides the places you added:

| Key | What it sets | Default |
| --- | --- | --- |
| `defaultDirectory` | A folder the first window starts in, or `null` for the places alone; `~` is the home directory | `null` |
| `onStartup` | See [Startup and new windows](#startup-and-new-windows) | `default` |

A new window takes its folders from the command that opened it: New Window
starts with the places, Duplicate Window brings this window's folders too.

## Theme

| Key | What it sets | Default |
| --- | --- | --- |
| `defaultTheme` | `auto`, `light` or `dark`; `auto` follows the system | `auto` |
| `lightTheme` | The colour theme painted in light mode | `light` |
| `darkTheme` | The colour theme painted in dark mode | `dark` |
| `onStartup`, `onNewWindow` | See [Startup and new windows](#startup-and-new-windows) | `default` |

The themes, each valid in either mode:

| | Light | Dark |
| --- | --- | --- |
| GitHub | `light`, `light_high_contrast`, `light_colorblind`, `light_tritanopia` | `dark`, `dark_dimmed`, `dark_high_contrast`, `dark_colorblind`, `dark_tritanopia` |
| Nightfox | `light_dayfox`, `light_dawnfox` | `dark_nightfox`, `dark_duskfox`, `dark_nordfox`, `dark_terafox`, `dark_carbonfox` |
| Tokyo Night | `light_tokyonight_day` | `dark_tokyonight` |
| Catppuccin | `light_catppuccin_latte` | `dark_catppuccin_mocha` |
| Gruvbox | `light_gruvbox` | `dark_gruvbox` |
| Gruvbox Material | `light_gruvbox_material` | `dark_gruvbox_material` |
| Kanagawa | `light_kanagawa_lotus` | `dark_kanagawa_wave` |
| Rosé Pine | `light_rose_pine_dawn` | `dark_rose_pine` |
| Dracula | | `dark_dracula` |
| Nord | | `dark_nord` |
| Everforest | `light_everforest` | |
| One Half | `light_one_half` | |
| Melange | `light_melange` | |
| Zenbones | `light_zenbones` | |

The themes that are not GitHub's keep their own backgrounds, and their other
colours are darkened or lightened where text would otherwise be hard to read.
Printing always gives dark text on white paper.

## Markdown

`markdown` decides what the renderer reads out of a document beyond
GitHub's dialect, which is always read. The app, `arto page` and the Quick
Look preview read the same section, so a document is read the same way in
all of them; what a standalone page leaves out is in
[CLI usage](./cli.md#rendering-a-standalone-page).

| Key | When on | Default |
| --- | --- | --- |
| `autoLinkUrls` | A bare URL becomes a link | on |
| `math` | `$…$` and `$$…$$` are formulas | on |
| `htmlEmbed` | A ` ```html-embed ` fence is drawn as the figure its HTML and CSS describe, as on Zenn, in a frame that runs no script and loads nothing but images | on |
| `wikiLinks` | `[[target]]` and `[[target\|label]]` link to another document | on |
| `superscript` | `^text^` is superscript | on |
| `subscript` | `~text~` is subscript | on |
| `definitionLists` | Definition lists, as PHP Markdown Extra and mdBook write them | on |
| `headingAttributes` | A trailing `{#id .class}` on a heading gives its id and classes | on |
| `smartPunctuation` | Quotes, dashes and ellipses take their typographic forms | on |
| `cjkEmphasis` | Emphasis pairs against East Asian punctuation, so `**強調。**` is emphasized | on |
| `headingPermalinks` | Each heading carries a `#` link, as on GitHub | off |

A change here applies to a document the next time it is rendered — when it
changes on disk, is reloaded, or is opened again — not to one already on
screen.

Turn one off when a document means the characters literally — `math` for a
document full of shell variables, `subscript` for one that writes `~5
minutes`.

`rawHtml` decides what becomes of HTML written into the Markdown:

| Value | Raw HTML |
| --- | --- |
| `filter` *(default)* | Passes through, except the tags GitHub filters (`<style>`, `<script>`, `<iframe>` and their kin), event handler attributes such as `onerror`, and `javascript:` URLs; other attributes, an inline `style` among them, are kept. A document whose HTML cannot be filtered whole is shown with all of its raw HTML escaped instead |
| `allow` | Passes through untouched |
| `escape` | Shows as written, so the document shows its own markup |

## Typography

How a document's text is set lives in `typography`, and the Reading pane of
the Preferences window sets the same keys:

```json
{
  "typography": {
    "measure": 60,
    "lineHeight": 1.5,
    "fontFamily": "sans",
    "customFontFamily": "",
    "fontSize": 16,
    "cjkFontLanguage": "auto"
  }
}
```

| Key | What it sets | Values |
| --- | --- | --- |
| `measure` | The longest a line of text runs, in em | 30–100 |
| `lineHeight` | The height of a line as a multiple of the text size | 1.2–2.2 |
| `fontFamily` | The face the text is set in | `sans`, `serif`, `mono`, `custom` |
| `customFontFamily` | The CSS `font-family` used with `custom` | e.g. `"Source Han Serif", serif` |
| `fontSize` | The size of the text in px; headings and code follow it | 12–24 |
| `cjkFontLanguage` | Whose faces CJK characters are drawn in | `auto`, `ja`, `zh-Hans`, `zh-Hant`, `ko` |

The defaults are the page as GitHub sets it. A measure of 40em holds about 40
Japanese characters or about 80 Latin ones, whichever script the document is
in. Code keeps its monospace face whatever is chosen.

`cjkFontLanguage` says whose faces Chinese,
Japanese and Korean characters are drawn in: `ja`, `zh-Hans`, `zh-Hant` or
`ko` name that language's faces after the Latin ones in the `sans`, `serif`
and `mono` stacks. `auto` names none and leaves the face to the system, as
GitHub does. It picks faces only — the language documents are read as, which
a screen reader follows, is left alone — and a `custom` face is used as
written.

The system faces (`-apple-system`, `ui-monospace` and their kin) leave the
stack whenever a CJK font language is chosen. On macOS that
moves Latin text from SF to Helvetica in `sans` and from SF Mono to Menlo in
`mono`. Other systems keep their Latin faces.

A value outside its range is drawn at the nearest end of it. A
`customFontFamily` is a comma-separated list that may hold only letters,
digits, spaces, quotes and `_ , - . +`, with any name holding more than
letters, digits, `_` and `-` in quotes; anything else leaves the text in the
`sans` face.

The full-width button in the header still lets one window ignore the measure,
and a printed page always runs the width of the paper. A PDF exported on macOS
is as wide as the measure, whatever the window's width. Zoom is separate: it
enlarges the whole page, images included, where `fontSize` sets only the text.
`arto page` and the Quick Look preview set the text the same way.

## Custom stylesheet

A `custom.css` next to `config.json` is your own stylesheet. Arto applies it
after its own in every window — documents, Preferences, and the diagram,
formula and image viewers — and when a document is printed. No setting turns
it on: the file being there does. Saving it applies it to the windows already
open, and removing or renaming it brings back Arto's own look. When it is a
symlink it is followed where it leads, and the link may be replaced or
repointed while Arto runs; an edit to the file it then points to is seen
after a restart.

The Appearance pane of the Preferences window shows where the file is and
whether there is one. Editing it from there first makes one when there is
none, holding examples that are all commented out, and never writes over one
that is there.

Arto does not check the file: what the WebView cannot read is skipped. A file
over 1 MiB, or one that cannot be read, is not applied. Pages written by
`arto page` and the Quick Look preview do not use it.

A `url()` or `@import` that names a remote address is allowed, and makes Arto
connect to that server. A window shows nothing until the stylesheet has loaded,
its `@import`s included, so a server slow to answer holds up every window that
opens. A relative address does not lead to a file beside the stylesheet; write
an absolute one, or a `data:` URL.

A stylesheet can rely on these:

- `html[data-theme]`, which names the theme in use (see [Theme](#theme))
- `.markdown-viewer`, the reading area
- `.markdown-body`, the document
- GitHub Primer's colour properties, such as `--bgColor-default`,
  `--fgColor-default` and `--fgColor-accent`. GitHub's themes define every
  one of them; an editor theme defines only the ones Arto itself reads,
  those three among them

Anything else, other class names included, may change in any release. The
face, size, line height and width set in [Typography](#typography) win over
rules on `.markdown-body`.

## Reading

| Key | What it sets | Default |
| --- | --- | --- |
| `showTime` | Whether the header shows how long the document takes to read, and how long is left | `true` |
| `wordsPerMinute` | Reading speed for scripts written in words | `230` |
| `charactersPerMinute` | Reading speed for Chinese, Japanese and Korean | `500` |
| `minMinutes` | A document shorter than this many minutes shows no reading time | `3` |
| `showChanges` | Whether what changed since the document was last read is marked: a line beside each block added or rewritten, a hairline where text was taken out, a dot on the headings they fall under. To compare, Arto keeps a copy of each document's source as last read, with the app's data; turning this off stops new copies being kept but does not remove those already kept. A document too large to copy is shown without changes, and once the copies outgrow their space the ones read longest ago go first | `true` |
| `ignoreWhitespaceChanges` | Whether a line whose words are only spaced differently counts as unchanged | `true` |
| `tickTasks` | Whether a click on a task list checkbox ticks the task in the file. Only that task's `[ ]` or `[x]` changes; when the file no longer holds the task where the page was drawn from, nothing is written and the checkbox goes back to what the file says. A tick is not marked as a change since the document was last read. Off, the checkboxes only show what the file says. Pages written by `arto page` and the Quick Look preview never tick | `true` |

## Panel

`sidebar` sets the panel — the file explorer, the documents read and the
starred ones — and the margin trace, the documents read before this one left
at the edge of the page.

| Key | What it sets | Default |
| --- | --- | --- |
| `defaultPinned` | Whether the panel starts pinned beside the document | `false` |
| `defaultWidth` | Its width, in px | `280` |
| `defaultShowAllFiles` | Whether the explorer lists files other than Markdown | `false` |
| `defaultZoomLevel` | The zoom of the panel's own text | `1.0` |
| `pinOn` | `click` pins the panel; `double_click` pins it, and a single click brings it out until the pointer leaves | `click` |
| `peekOnHover` | Whether resting the pointer on the rail brings the panel out | `true` |
| `onOpen` | `keep_open` leaves the panel out after a document is opened from it; `close_panel` puts it away | `keep_open` |
| `minContentWidth` | The width, in px, the document keeps before the panel and the trace give way | `640` |
| `recentTrace` | When the trace is drawn: `never`, `hidden_when_sidebar` (not while the panel is out) or `always` | `hidden_when_sidebar` |
| `recentTraceCount` | How many documents the trace names | `6` |
| `onStartup`, `onNewWindow` | See [Startup and new windows](#startup-and-new-windows) | `default` |

## Windows

| Key | What it sets | Default |
| --- | --- | --- |
| `windowSize.defaultSize` | A new window's width and height | 1000 × 800 px |
| `windowPosition.defaultPositionMode` | `coordinates` puts a new window at `defaultPosition`; `mouse` puts it at the cursor | `coordinates` |
| `windowPosition.defaultPosition` | Where a new window opens within the screen's usable area; 50 % × 50 % centres it | 50 % × 50 % |
| `windowPosition.positionOffset` | How far, in px, a new window steps aside from one already where it would open | 20 × 20 |
| `zoom.defaultZoomLevel` | The zoom a window opens at; `1.0` is 100 % | `1.0` |

A width, height or position is written with its unit, in px or as a
percentage of the screen:

```json
{
  "windowSize": {
    "defaultSize": {
      "width": { "value": 1000, "unit": "pixels" },
      "height": { "value": 80, "unit": "percent" }
    }
  }
}
```

Each of the three also takes `onStartup` and `onNewWindow`; see
[Startup and new windows](#startup-and-new-windows).

## Built-in lenses

`builtin` sets how the [Built-in lenses](./lenses.md#built-in-models) run
their models in the [engine](./engines.md) extension.

| Key | What it sets | Default |
| --- | --- | --- |
| `device` | `auto` lets the engine use the GPU it finds and moves to the processor when the GPU fails; `cpu` keeps the models on the processor from the start | `auto` |

## Mounts

`mounts` lists sources of documents other than the disk — a knowledge base,
a wiki — each read through a driver, a program of its own that Arto starts
when the source is first opened and stops when Arto quits. A driver is an
[extension](./extensions.md) added in Preferences, or a program of the
reader's own; writing one is described in [Writing a driver](./drivers.md).

```json
{
  "mounts": [
    {
      "id": "wiki",
      "label": "Team wiki",
      "command": ["wiki-driver", "--stdio"],
      "settings": { "workspace": "acme" }
    },
    {
      "id": "handbook",
      "label": "Handbook",
      "driver": "slite"
    }
  ]
}
```

| Key | What it holds |
| --- | --- |
| `id` | What the source is known by: letters, digits, `-` and `_`, unique among the mounts |
| `label` | What the panel calls it |
| `driver` | The id of the extension that is the driver, such as `slite`. Omit `command` when using this |
| `command` | A driver of the reader's own: the program, then its arguments, run without a shell. Omit `driver` when using this |
| `settings` | Handed to the driver; what it may hold is the driver's to say |

Each source is shown in the panel's Places face below the folders, and its
documents are read like files: they keep their place in the history, the
stars and the highlights, as long as the mount keeps its `id`. Arto only
reads a source, never writes to it. A source whose `driver` names an
extension that is not installed is left in this file and out of the panel;
Preferences > Drivers still lists it, and adding the extension brings it
into the panel. A mount with a mistake in it — an empty or repeated `id`,
neither or both of `driver` and `command` — is left out, and the others
still apply. Sources can also be added, renamed, set up and removed in
Preferences > Drivers. A secret saved there is kept in the system's
credential store, not in this file.

## Editor support

The file names its JSON Schema on its first line:

```json
{
  "$schema": "https://raw.githubusercontent.com/arto-app/Arto/main/schemas/config.schema.json"
}
```

An editor that reads JSON Schema — VS Code, or any editor running
`vscode-json-languageserver` — then completes every key and value, shows what
each one does on hover, and marks a value Arto would reject. It also marks a
key Arto does not know: Arto ignores such a key and drops it the next time it
saves the file, so a misspelled one is worth fixing while it is still there.

Arto adds the line itself the first time it saves the file. A file written
before that can have it added by hand; a `$schema` that points somewhere else
is kept as it is.

The schema describes Arto as it is on `main`, so a key added since the
release you run is offered before that release reads it. The schema itself
is generated from the configuration types, at
[`schemas/config.schema.json`](../../schemas/config.schema.json).
