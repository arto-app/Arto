# Themes

The palettes of the colour themes Arto offers beside GitHub's, one file per
theme in Ghostty's theme format: `palette = N=#rrggbb` for the sixteen
colours, then `background`, `foreground` and `cursor-color`. The build turns
each into the design tokens the stylesheets read
(`frontend/build/named-themes.ts`).

A file is named as `config.json` names the theme, which starts with `light_`
or `dark_`: whether a theme is dark is read off its name. Adding one takes the
file, its licence, a row in `SOURCES.md` and a variant of `ColorTheme` in
`crates/arto-config/src/color_theme.rs`.

A theme is taken only when its own licence lets it be copied and shipped, and
that licence has to travel with it. `SOURCES.md` says where each came from,
and `LICENSES/` holds the texts it names. Both are built into the executables
(`crates/arto-page/src/theme_licenses.rs`), which show them in Preferences →
About and with `arto page --theme-licenses`.

Left out for their licence: the Ayu themes of the iTerm2 Color Schemes
collection, whose licence it does not know, and its Solarized ones, which are iTerm2's own under the GPL.
