# Writing an engine

An engine runs the models of Arto's [Built-in lenses](./lenses.md#built-in-models):
the translator, a local chat model. It is a program of its own, released as
an [extension](./extensions.md): Arto starts it when a Built-in lens first
asks, hands it texts and the model to run them through, and stops it when it
has had nothing to do for a while. One engine serves every window.

An engine is handed the path of a model file Arto has downloaded and checked,
or that the reader chose. It reaches the network for nothing and writes no
file. What Arto does with the answers — where they are shown, which are kept
— is Arto's, and the same for every engine.

## The connection

Arto writes to the engine's standard input and reads its standard output.
What the engine writes to its standard error is kept in Arto's log.

Messages are JSON-RPC 2.0 in the framing of the Language Server Protocol, as
Arto's [drivers](./drivers.md#the-connection) speak it: a `Content-Length`
header, a blank line, then that many bytes of JSON. Standard output carries
only protocol messages. Arto may send a request before the previous one is
answered, and matches answers to requests by id; the engine may answer them
in any order.

Rust engines can take the message types from the `arto-engine` crate in this
repository. Any language that can read and write the framing will do.

## Methods

### `initialize`

The first request, and the only one before it is answered.

```json
{"protocolVersion": 1, "device": "auto"}
```

`device` is where to run the models: `auto` for a GPU when the engine finds
one it can use and the CPU otherwise, `cpu` for the CPU alone. Arto asks for
`cpu` when the reader chose it in Preferences, and when a session on the GPU
has failed. An `initialize` naming a protocol version the engine does not
speak is refused with error `-32600`. The answer says what the engine is and
what it can do:

```json
{
  "engine": {"name": "llama.cpp", "version": "1.0.0", "backend": "metal"},
  "capabilities": {
    "translate": true,
    "chat": true,
    "concurrency": 16,
    "progress": true,
    "modelFile": "required"
  },
  "devices": [{"name": "MTL0", "description": "Apple M2", "backend": "Metal", "memoryTotal": 17179869184}]
}
```

- `backend` is what runs the models: `metal`, `vulkan`, `cpu`.
- `translate` and `chat` say which requests the engine answers. Arto asks
  only for what is offered; a capability left out is one the engine lacks.
- `concurrency` is how many texts the engine works on at once. Arto keeps
  no more than this many requests in flight.
- `progress` says whether [`engine/progress`](#engineprogress) is sent.
- `modelFile` says what the engine does with the `model` of a request:
  `required` when every request has to name one, `optional` when the engine
  has a model of its own to use otherwise, `unused` when it ignores the
  field.
- `devices` lists what inference can run on, the one it uses first.

Arto calls `initialize` once right after adding the extension, to learn what
it offers and to let it warm up whatever it caches, and again at the start of
every session.

### `engine/translate`

```json
{"model": "/path/to/plamo.gguf", "direction": "ja-en", "texts": ["…", "…"]}
```

`direction` is spelled as `translation.direction` is in Arto's
[configuration](./lenses.md#built-in-models): `"ja-en"` for Japanese and
English in whichever direction the text calls for, or
`{"from": "auto" | "en" | "ja", "to": "en" | "ja"}` for a fixed destination.
`model` is the absolute path of the model file, left out when `modelFile`
said a request needs none.

### `engine/chat`

```json
{"model": "/path/to/chat.gguf", "system": "Answer briefly.", "contextLength": 4096, "texts": ["…"]}
```

Each text is a message put through the model's own chat template, with
`system` as the system prompt when there is one. `contextLength`, optional,
is the context the model is loaded with, in tokens.

### The answer to a request

Both requests are answered with one entry for each text, in the same order:

```json
{"texts": [{"text": "…"}, {"error": {"code": -32022, "message": "…"}}]}
```

A text that ends without an answer takes nothing from the others. The
request as a whole fails only for what no text can answer: a model that
cannot be loaded, a device that cannot run it, a cancellation.

### `engine/progress`

A notification from the engine while a model loads, sent only by an engine
whose `progress` capability is set:

```json
{"model": "/path/to/plamo.gguf", "loaded": 0.42}
```

`loaded` runs from 0 to 1. Arto shows it to the reader while they wait.

### `$/cancelRequest`

A notification from Arto, as in the Language Server Protocol: `{"id": 7}`
gives up on the request with that id. The engine stops working on it and
answers it with error `-32800`.

### `exit`

A notification from Arto: the session is over, and the engine should exit.
Arto also closes the engine's standard input, which an engine should treat
the same way. An engine that is still running a little later is stopped.

## Errors

An error answer's `message` is shown to the reader, so it is written for
them.

| Code | Meaning |
| --- | --- |
| `-32020` | The model file cannot be read, or is not a model this engine loads |
| `-32021` | No device can run the model |
| `-32022` | The model produced no usable answer for the text |
| `-32023` | Inference failed; the message says why |
| `-32024` | This processor lacks instructions the engine was compiled for; the message names them. Answered to `initialize`, before any model is touched |
| `-32800` | The request was cancelled |

`-32022` and `-32023` are also the codes of a single text's error. Any other
code is shown as a failure of the engine.

Arto reads no message larger than 8 MiB; an engine that sends one ends the
session. An engine that exits during a request, or does not answer within
the time the lens allows, is started again for the next request.
