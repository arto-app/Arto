# Apply the reader's own stylesheet after Arto's, remote resources included

Status: Accepted

## Context

Readers want what the settings do not reach: the colour of the paper, the look
of a heading, how a page breaks in print. CSS reaches all of it, and can also
name addresses on the network, while Arto is offline by default.

## Decision

A stylesheet the reader writes is applied after Arto's own, in the app's
windows and in print, and not in standalone pages or the Quick Look preview.
It may fetch remote resources, and the reader is told that it makes Arto
connect to those servers.

## Alternatives considered

- Add a setting for each thing a reader wants changed. The list has no end,
  and every setting has to be kept from then on.
- Refuse remote addresses. The reader writes the file, so what it names is
  what they asked for.
- Apply it to standalone pages and the Quick Look preview too. A written page
  would then look different depending on whose machine wrote it.

## Consequences

- The network is reached for one more thing, and only as far as the reader
  writes it.
- What a stylesheet can rely on is a short list Arto promises; one leaning on
  anything else may break in any release.
