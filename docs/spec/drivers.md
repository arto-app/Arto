# Writing a driver

A driver brings the documents of a mounted source — a knowledge base, a
wiki — into Arto. It is a program of its own: Arto starts it when the source
is first needed, asks it for what the reader opens, and stops it when Arto
quits. Arto shows the source as a tree in the panel, and reads its documents
as it reads files, but never writes to it.

The driver owns everything about the service it speaks to, signing in
included. Arto never sees the service's credentials.

## The connection

Arto writes to the driver's standard input and reads its standard output.
What the driver writes to its standard error is kept in Arto's log.

Messages are JSON-RPC 2.0, each preceded by a `Content-Length` header, as in
the Language Server Protocol:

```text
Content-Length: 76\r\n
\r\n
{"jsonrpc":"2.0","id":1,"method":"source/children","params":{"key":"guide"}}
```

Arto may send a request before the previous one is answered, and matches
answers to requests by id; a driver may answer them in any order. A request
not answered within thirty seconds is given up on.

## Keys

Every document and every folder of the source is named by a key the driver
chooses: a string Arto never looks inside, only hands back. A key goes on
naming the same thing for as long as the source has it — across renames and
moves, and from one run of the driver to the next — because Arto keeps keys
in the reader's history, bookmarks and highlights.

## Entries

A key is described to Arto by an entry:

```json
{"key": "Xk2c9", "title": "Onboarding", "kind": "both", "url": "https://example.com/Xk2c9"}
```

- `kind` is `document` (can be read), `container` (has entries under it), or
  `both` — a page with pages under it.
- `url`, optional, is where the source itself shows it, for the reader to
  open there.

## Methods

### `initialize`

The first request, and the only one before it is answered; anything else is
refused with error `-32002`.

```json
{"protocolVersion": 1, "settings": {"workspace": "acme"}}
```

An `initialize` naming a protocol version the driver does not speak is
refused, with error `-32600`. `settings` is what the reader wrote for this
mount in Arto's configuration, passed through untouched. The answer is the
top of the source, which the panel shows as the mount's own row, and what the
driver can do beyond the methods every driver answers:

```json
{"root": {"key": "", "title": "Acme", "kind": "container"},
 "capabilities": {"fetch": true, "search": true}}
```

A capability left out, or `false`, is one the driver does not have, and Arto
never asks for it: `fetch` for [`source/fetch`](#sourcefetch), `search` for
[`source/search`](#sourcesearch). What a source cannot do, Arto leaves out
for that source.

### `source/children`

`{"key": "…"}` is answered with the entries directly under it, in the order
the source shows them: `{"entries": [ … ]}`.

### `source/read`

`{"key": "…"}` is answered with the document:

```json
{"title": "Onboarding", "text": "# Onboarding\n…", "url": "https://example.com/Xk2c9"}
```

`text` is Markdown. What the source knows about the document beyond its text
— its owner, its review state, its columns in a table — goes in a YAML
frontmatter block at the top, which Arto shows as a table above the
document.

### `source/resolve`

A relative link to a Markdown document — a target ending in `.md` — is
resolved by the driver, as written. Other relative links in a mounted
document are not followed.

```json
{"from": "Xk2c9", "target": "Setup.md"}
```

`from` is the key of the document the link is written in, and `target` the
link as written, without its fragment. The answer is the key it leads to, or
`null` when it leads nowhere in the source: `{"key": "Ym3d1"}`.

### `source/fetch`

A file a document names that is not a document — an image — is asked for by
the document it is named in and the name as written:

```json
{"from": "Xk2c9", "target": "images/chart.png"}
```

The answer is the file's media type and its bytes in standard Base64:
`{"mediaType": "image/png", "data": "iVBORw0…"}`. A name that leads to
nothing is answered with error `-32011`. A file is drawn only if its answer
fits in one message (see [Errors](#errors)).

### `source/search`

`{"query": "onboarding", "limit": 50}` is answered with the documents of the
whole source that match what the reader typed, best first and at most
`limit`: `{"entries": [ … ]}`. How a query matches is the source's own.

### `source/changed`

A notification from the driver, sent whenever it learns that something it
answered may be out of date. `{"keys": [ … ]}` names what changed; an empty
list means anything may have. Arto asks again for what it is showing.

### `exit`

A notification from Arto: the session is over, and the driver should exit.
Arto also closes the driver's standard input, which a driver should treat
the same way.

## Errors

An error answer's `message` is shown to the reader, so it is written for
them. Two codes have a meaning of their own:

- `-32010`: the reader has to sign in first. The message says how, such as
  the command to run.
- `-32011`: nothing is under the key any more.

Any other code is shown as a failure to reach the source.

Arto reads no message larger than 8 MiB. A driver built on Arto's own
server answers a request whose answer would be larger with an error
instead; any other driver that sends one ends the session.
