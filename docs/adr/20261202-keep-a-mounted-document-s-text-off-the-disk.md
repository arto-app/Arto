# Keep a mounted document's text off the disk

Status: Accepted

## Context

A knowledge base decides who may read each of its documents, and can take
that back. A copy of a document's text on the reader's disk is outside that
decision: it outlives the reader's access, any program running as the reader
can open it, and it travels into backups.

Arto keeps some things about the documents it reads: the version last read,
to show what changed; a lens's answer, which can be the whole document in
another language; the words of a highlight.

## Decision

The text of a document from a mounted source, and anything kept that holds
it — the version last read, a lens's answer, a highlight's words — stays in
Arto's memory and is never written to disk. What Arto writes about such a
document holds only its name, its title and what the reader did with it.

## Alternatives considered

- Keep a cache of mounted documents on disk, as files or in a store of the
  app's own. Reading offline and across restarts would work, but the copy
  would outlive the reader's access and be open to any program the reader
  runs.
- Encrypt that cache. Other programs could no longer read it, but the copy
  would still outlive the reader's access to the source, which is what
  keeping the text off the disk is for.

## Consequences

- A mounted document can be read only while its source can be reached, or
  while Arto still holds it from this session.
- Changes since the last read, lens answers and highlights of a mounted
  document do not survive quitting Arto.
- Revoking a reader's access leaves none of the document's text on their
  disk.
