# Name a document by its source and the source's own key

Status: Accepted

## Context

Every document Arto read was a file, and a path named it: the history, the
bookmarks, the highlights, the tree and the link a click follows all hold
one. A knowledge base or a wiki keeps its documents in a service, where a
document has an id rather than a path, is renamed and moved without its id
changing, and can be both a document and the parent of others.

## Decision

A document is named by its source and a key the source gives it. A file is
one kind of source, named by its path as before; a mounted source names its
documents by keys only its driver understands, and Arto asks the driver for
everything about them — their children, their text, where a link in them
leads. What a driver returns is kept in the app's cache, never as files a
reader or another program could open.

## Alternatives considered

- Copy a mounted source onto disk and read it as files. Every part of Arto
  would work unchanged, but a document's path would follow its title, so a
  rename would break the history, the bookmarks and the highlights; a copy
  would be shown as current however old it was; and what the reader had no
  longer access to would stay on disk.
- Keep paths, and give a mounted source a path prefix that names no real
  directory. Every place that reads the disk would fail on those paths
  without the compiler pointing at any of them.
- Have the operating system show the source as a real directory, through
  File Provider, FSKit or FUSE. On macOS the first two need a paid Apple
  developer membership that the project does not hold, and FUSE needs the
  reader to install a system extension.

## Consequences

- Renaming or moving a document in its source keeps its history, bookmarks
  and highlights.
- What only a file has — revealing it in the Finder, copying its path,
  handing it to another app — is offered for files only.
- What looks at a whole folder at once, such as the documents linking to the
  one on screen, works on a mounted source only as far as its driver can
  answer for it.
- A mounted source can be read offline only as far as the cache holds it.
