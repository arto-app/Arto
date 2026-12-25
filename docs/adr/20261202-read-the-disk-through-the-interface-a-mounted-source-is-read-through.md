# Read the disk through the interface a mounted source is read through

Status: Accepted

## Context

A mounted source answers Arto through a driver: what is under a key, the
text of a document, where a link leads, what changed. The disk could answer
the same questions, or Arto could go on reading files its own way and ask a
driver only for what is not a file.

Reading files apart meant two ways of doing everything a reader does — two
trees in the panel, two ways of loading a document, of following a link, of
noticing a change — and it left the driver's interface tried only by what
the first driver happened to need. What the disk offers that a driver could
not say, such as the images a document names or a search across the source,
showed up only as a feature that was missing for mounted sources.

## Decision

Everything Arto does with a source, it does through one interface, and the
disk is one source among them. What only some sources can do — show a file
in the Finder, write a ticked task back, search everything they hold — is
something a source says it can, not something Arto decides by which source
it is.

## Alternatives considered

- Read files Arto's own way and ask drivers only about mounted sources. Every
  part of the reader exists twice, and the interface is never held to doing
  what the reader already does for files.

## Consequences

- The panel, the reader, link following and change notices are written once.
- What the disk needs from the interface — the files a document names, a
  search across the source — is in the protocol, so a driver can offer it
  too.
- A source that cannot do something says so, and Arto leaves that out for
  it; it is never decided by checking whether the source is the disk.
