# Paint an editor theme with Primer tokens derived from its palette

Status: Accepted

## Context

Everything Arto draws — the document, code, diagrams, its own interface —
takes its colours from Primer's design tokens, which GitHub defines for its
own themes alone. The themes readers know from their editors are published as
terminal palettes: sixteen colours, a background and a foreground. Those
colours were chosen for code on one ground, and several cannot be read as
prose, as a link or on a tinted block.

## Decision

An editor theme is kept as its published palette, and its Primer tokens are
derived from that. The background is the palette's own. A colour that text is
drawn in is moved toward black or white as far as it takes to reach WCAG AA
on the grounds it is drawn on, and no further.

## Alternatives considered

- Write each theme's tokens by hand. Two dozen themes of some seventy tokens
  would each have to be checked, and corrected again, whenever a stylesheet
  reads one more token.
- Use the palette's colours as they are. Comments, links and yellow text fall
  below what can be read in most of the light themes and some dark ones.

## Consequences

- A theme can be added from its palette and its licence alone.
- Some colours differ from the ones the theme has in an editor.
- Themes that lean on low contrast come out with more of it than their
  authors chose.
