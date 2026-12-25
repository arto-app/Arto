# Name a document by its source and the source's own key

Status: Accepted

## Context

Every document Arto read was a file, and a path named it: the history, the
bookmarks, the highlights, the tree and the link a click follows all hold
one. A knowledge base or a wiki keeps its documents in a service, where a
document has an id rather than a path, and is renamed and moved without its
id changing.

## Decision

A document is named by its source and a key the source gives it. A file is
named by its path, as before; a document of a mounted source is named by a
key only that source understands.

## Alternatives considered

- Copy a mounted source onto disk and name its documents by the paths of
  the copies. A path would follow a document's title, so renaming or moving
  it in its source would break the history, the bookmarks and the
  highlights that named it.
- Give a mounted source a path prefix that names no real directory. Every
  place that treats a path as a file would fail on those paths without the
  compiler pointing at any of them.
- Have the operating system show the source as a real directory, through
  File Provider, FSKit or FUSE. On macOS the first two need a paid Apple
  developer membership that the project does not hold, and FUSE needs the
  reader to install a system extension.

## Consequences

- Renaming or moving a document in its source keeps its history, bookmarks
  and highlights.
- What Arto keeps about documents holds names that are not paths, so nothing
  can take one for a file without asking its source.
