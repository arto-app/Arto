# Compile the macOS app on Linux

Status: Accepted

## Context

Hosted macOS runners are scarce: jobs waiting for one are cancelled when none
comes free, and a release waits for its macOS app before Homebrew hears of it.
Nearly all of the time a release spent on a Mac went into compiling Rust.

## Decision

The macOS app a release ships is compiled and linked on Linux, against Apple's
SDK. A Mac does only what nothing else can: compile the Swift Quick Look
extension, sign, and make the DMG.

## Alternatives considered

- Keep compiling on a Mac with the build tools downloaded ready-made. It halves
  the time, but what is left is still mostly Rust, and still grows with it.
- Cross-compile with zig. It needs less set up, but links a C++ runtime of its
  own into the app and records an SDK version of its own choosing, by which
  macOS decides how the app looks and behaves.

## Consequences

- The toolchain that compiles a release is the one every pull request
  cross-compiles with, so what breaks it shows before a release.
- The SDK the app is built against is pinned by this repository rather than by
  the runner, and moves only when somebody moves it.
- An app built locally on a Mac is linked by Apple's linker, a released one is
  not. What only the released app does has to be tried on the bundle a workflow
  made.
