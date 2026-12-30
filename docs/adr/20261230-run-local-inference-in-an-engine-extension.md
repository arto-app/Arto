# Run local inference in an engine extension

Status: Accepted

## Context

The Built-in lenses ran their models inside Arto: llama.cpp compiled into the
app on Apple silicon, and a WebAssembly build of it, loaded into the window,
everywhere else. Every reader downloaded and built both, though most never
open a Built-in lens. The WebAssembly engine was several times slower than a
native one, and a fix to either engine waited for a release of Arto.

## Decision

Arto includes no inference engine. The models of Built-in lenses run in an
engine: an extension the reader adds the way they add a driver, which Arto
starts as a program of its own and talks to over its standard streams. Arto
keeps what is not inference — splitting a document into texts and putting the
answers back, the saved answers, the download of a managed model and the
consent to its licence, the preferences.

## Alternatives considered

- Keep the engine in Arto behind a build feature or as a second download of
  Arto. Every release would still build and carry it, and there would be two
  Artos to keep.
- Keep the WebAssembly engine for readers who have not added the extension.
  Two engines to keep in step, and the slow one for everyone by default.
- Ask a model server the reader runs, such as Ollama. That is the setup step
  the Built-in lenses exist to spare the reader.
- Load the engine into Arto's process as a library. A crash would take the
  app with it, and Rust has no stable ABI to load one by.

## Consequences

- Local inference works only once the reader has added an engine extension;
  a Built-in lens without one says so and offers to add it.
- Arto's executables, build and licences lose llama.cpp and the WebAssembly
  engine, and an engine is released and fixed apart from Arto.
- An extension's manifest says what kind of program it is, since not every
  extension is a driver any more.
- Every request crosses a process boundary, and the engine's process is
  Arto's to start, stop and start again.
