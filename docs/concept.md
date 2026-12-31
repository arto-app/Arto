# Concept

This document describes what Arto is for and the ideas every design decision
rests on. It is rewritten in place as the concept evolves; decisions built on
it are recorded as ADRs.

## What it is

A desktop app for reading Markdown, locally and offline.
The name is short for "Art of Reading".

## Who it is for

People who spend their day reading Markdown — documentation, notes, specs,
the output of other tools — and want it to read well, without a browser, a
server or an editor in the way.

## Principles

- **Reading, not writing.** Typography, whitespace and navigation are chosen
  for long reading. The document on disk is never changed by reading it;
  the one exception is a task the reader ticks off, which is written back
  to the file.
- **Offline by default.** Everything the renderer needs is compiled into the
  binary. Nothing leaves the machine unless the document or the reader's own
  stylesheet names it by URL, the reader opens a lens they configured, the
  reader reads a source they mounted, or the reader looks for, adds or checks
  for updates to an extension.
- **Out of the way.** One document to a window, a panel that comes and goes,
  and every keystroke rebindable.

## Where documents come from

Most documents are files on disk. Some of what a reader reads all day lives
in a service instead — a team's knowledge base, a wiki — and is Markdown in
all but where it is kept. A reader can mount such a source, and a driver they
added for the service brings its documents into Arto, to be read the way a
file is read. Such a
document is read only: Arto never writes to the source.

## What it does not do

- Edit Markdown. Arto is a reader; editing belongs to the reader's editor.
  Ticking a task is not editing: it changes the task's mark and nothing else.
- Publish or sync documents. A document from a mounted source is read from
  it, not copied onto disk to be read there.
- Render other markup languages.
