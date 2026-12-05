# Run a driver as a program of its own over its standard streams

Status: Accepted

## Context

Each service a reader might mount — a knowledge base, a wiki, a code host —
has its own API, its own sign-in and its own release cycle. Building every
one of them into Arto would tie the app's releases to services it does not
control, and would leave out the services nobody here uses.

## Decision

A driver is a separate program. Arto starts it, and the two speak JSON-RPC
2.0 in LSP's framing over the program's standard input and output — the
framing Arto's own socket protocol already uses. The driver owns its
service's sign-in; Arto never sees the credentials. Files on disk are not a
driver: Arto reads them itself.

## Alternatives considered

- Build the drivers into the app. Each would ship and be fixed only with an
  Arto release, and a service could be added only by changing Arto.
- Load drivers as dynamic libraries. A library shares the app's process, so
  a crash takes the app down, and Rust has no stable ABI to load one by.
- Load drivers as WebAssembly. Most services' SDKs and sign-in flows do not
  run in a WebAssembly sandbox without a host API of Arto's own for network
  and keychain access.

## Consequences

- A driver can be written in any language, and released on its own.
- A driver that crashes or hangs loses its source, not the app.
- Every request to a source crosses a process boundary, so Arto keeps what
  it was told rather than asking again for each redraw.
