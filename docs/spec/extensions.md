# Extensions

An extension is a program released on GitHub by its author that Arto runs
for the reader: a [driver](./drivers.md) for one service, or an
[engine](./engines.md) that runs the models of the Built-in lenses. Arto
includes none: a service appears in Arto only after the reader has added its
driver, and a Built-in lens runs only once an engine is added. For Slite the
driver is `arto-app/arto-driver-slite`; the engine Arto offers to add is
`arto-app/arto-engine-llama`.

A driver is offered as a kind of source once added. An engine is not a
source; the Built-in lenses use it without being told which.

## Adding, updating and removing

In Preferences > Drivers, the reader names a repository as
`owner/repository`. Arto looks at its latest release, prereleases aside, and
shows the extension's name, its version and where it comes from. Nothing is
installed until the reader accepts, and what is installed is the release they
were shown.

An extension is updated only when the reader checks it for updates and
accepts what was found. A download that fails or is damaged leaves the
installed version in place and working. Sources that use the extension start
again from the new version by themselves.

Arto reaches the network for extensions only when the reader finds one, adds
one or checks one for updates. It never does so on its own, not at launch
either.

An installed extension can only be updated from the repository it was added
from. Another repository's extension with the same id is refused until the
installed one is removed, and a repository that has moved to another owner is
reported rather than followed.

Removing an extension keeps the sources that use it and their saved secrets.
Until it is added back they are out of the panel, and Preferences > Drivers
says which extension each is missing; a document of theirs that is already
open, or reached from the history, the stars or a highlight, says the same.
A source set up while Arto still included its driver waits for that
driver's extension the same way.

## What an extension may do

An extension is a program that runs with the reader's own permissions: it can
read and write what they can, and use the network. Arto does not confine it.

The checksum in a release shows that the program arrived undamaged. It comes
from the same release as the program, so it does not show who made either,
nor that the program is safe. Whoever controls the repository decides what is
installed, which is why Arto shows the repository and asks before adding
anything.

## Secrets

An extension can ask for one secret, such as an API key. The reader enters it
for each source in Preferences, and Arto keeps it in the system's credential
store, never in `config.json`. It reaches the driver as one of its settings
in `initialize`, over the driver's standard input, and is not put in its
arguments or its environment. A saved secret takes the place of a setting of
the same name in `config.json`.

Removing a source removes its secret. A secret belongs to the source rather
than to the extension, so an extension added later under the same id is given
it; Arto names the sources concerned before the reader accepts.

## Releasing an extension

The latest release of the repository holds the program for each system, as
it is rather than in an archive, and `arto-extension.json`:

```json
{
  "manifestVersion": 2,
  "kind": "driver",
  "id": "wiki",
  "name": "Team wiki",
  "version": "1.2.0",
  "description": "Read the team wiki in Arto",
  "protocolVersion": 1,
  "secret": {
    "setting": "apiKey",
    "label": { "en": "API key", "ja": "API キー" },
    "hint": { "en": "Create a key under Settings > API." }
  },
  "executables": {
    "aarch64-apple-darwin": {
      "asset": "wiki-driver-aarch64-apple-darwin",
      "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
    }
  }
}
```

| Key | What it holds |
| --- | --- |
| `manifestVersion` | The version of this format, `2`. A manifest of version `1`, which had no `kind`, is read as a driver's |
| `kind` | What the program is: `driver` or `engine`. Left out, `driver` |
| `id` | Names the extension: at most 64 lowercase letters, digits and `-`, not starting with `-`. A source's `driver` names a driver by it. It stays the same from release to release |
| `name` | What the reader sees it called, in at most 100 characters |
| `version` | The version of this release: letters, digits, `.`, `-` and `+`, at most 64 |
| `description` | Optional. One line on what it is for, in at most 500 characters |
| `protocolVersion` | The version of its kind's protocol it speaks: the [driver protocol](./drivers.md) or the [engine protocol](./engines.md), both `1` |
| `secret` | Optional, and for a driver only. The secret the reader is asked for: the `setting` it is handed over as, made of letters, digits, `_` and `-`; its `label`; and optionally a `hint` on where to get it. Both texts are written by language code, with `en` required |
| `executables` | The program for each system: its `asset`, a file of the same release named with letters, digits, `-`, `_` and `.`, and its SHA-256 in hexadecimal |

The systems are `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
`aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` and
`aarch64-pc-windows-msvc`. An extension is offered on the systems it has a
program for. Keys not listed here are ignored.

The manifest may be 64 KiB large and a program 128 MiB. Arto starts the
program without arguments. On a Mac with Apple silicon it has to be signed,
at least ad hoc, for the system to run it.

Publish a release only once all its files are in it: readers are offered the
latest release from the moment it is out.
