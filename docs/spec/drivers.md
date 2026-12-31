# Writing a driver

A driver brings the documents of a mounted source — a knowledge base, a
wiki — into Arto. It is a program of its own: Arto starts it when the source
is first needed, asks it for what the reader opens, and stops it when Arto
quits. Arto shows the source as a tree in the panel, and reads its documents
as it reads files, but never writes to it.

A driver owns everything about the service it speaks to, signing in included.
There are two ways to use one. Released as an [extension](./extensions.md),
it is added from Preferences and can have Arto keep a secret for it. Started
by a command of the reader's own, it keeps its credentials itself.

## Connecting a custom driver

The custom driver option is for programs that implement this protocol. A
command that prints Markdown once, an ordinary service CLI, and an MCP
server do not implement it merely by using standard input and output.
Obtain an Arto-compatible driver from its author or implement one using
the reference below.

In Preferences > Drivers, choose Custom driver and add a source. Give the
connection a name, then enter the executable's absolute path on the first
line of Command and each argument on a separate following line. For a
driver that accepts a profile argument, this might be:

```text
/absolute/path/to/my-driver
--profile
work
```

These are three separate arguments to process creation: the executable
and two arguments. A path containing spaces stays on one line without
quotes. Arto does not run a shell, expand `~` or environment variables, or
interpret pipes. For a script, use the interpreter's absolute path as the
executable and the script's absolute path as its first argument.

Driver settings accepts any JSON value, passed unchanged in the first
`initialize` request. The driver author defines its fields; Arto has no
universal service URL or API key field for custom drivers. For example,
`{"workspace": "example"}` is useful only if that driver accepts a
`workspace` setting. Leave `null` if no settings are needed. Settings are
stored in `config.json`, not the system credential store.

Command edits are saved automatically. JSON edits are saved with Apply
settings. Test connection starts a temporary driver process and checks
initialization; it does not verify reading every document. The configuration
form includes setup guidance and this protocol reference for offline use.

## Implementing a driver

Every driver answers `initialize`, `source/children`, `source/read` and
`source/resolve`. Search and file fetching are optional. Keep the process
alive to answer multiple requests, use stable entry keys, and exit on the
`exit` notification or standard input EOF.

Rust authors can implement the `arto_driver::Driver` trait and call
`arto_driver::serve` to handle framing, dispatch, initialization checks and
notifications. Other languages can implement the same wire protocol
directly; no Rust dependency is required.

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

The header's length is the number of UTF-8 bytes in the JSON body. The
header ends with a blank CRLF line; the body does not need a trailing
newline. Flush standard output after each message. Standard output carries
only protocol messages, never logging or a startup banner.

For example, these are the JSON bodies of a minimal initialization exchange
(each body must have its own framing header):

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"settings":null}}
```

```json
{"jsonrpc":"2.0","id":1,"result":{"root":{"key":"root","title":"My source","kind":"container"},"capabilities":{}}}
```

Answer each request with the same `id`, containing either `result` or an
`error` object such as `{"code":-32011,"message":"Document not found"}`.
Notifications have no `id` and receive no response.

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
mount in Arto's configuration, passed through untouched, with the secret of
an [extension](./extensions.md#secrets) added to it. The answer is the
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

A page with pages under it can link to them after its text. Arto draws the
links as a row of compact labels when they are in an element of the class
`source-children`:

```html
<nav class="source-children">
<a href="Setup.md">Setup</a>
<span class="source-child-link">A page that cannot be opened</span>
</nav>
```

`source-child-link` gives the same look to an entry that is not a link.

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
