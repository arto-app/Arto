# Reading Slite

`arto-driver-slite` is a driver that brings a Slite workspace into Arto, read
only. Arto never writes to the workspace.

## Mounting a workspace

Install the driver where Arto can run it, then add a mount for it to
`config.json` (see [Configuration](./configuration.md)):

```json
{
  "mounts": [
    {
      "id": "acme",
      "label": "Acme Slite",
      "command": ["arto-driver-slite"],
      "settings": {
        "apiKeyCommand": ["security", "find-generic-password", "-s", "slite", "-w"]
      }
    }
  ]
}
```

The driver signs in with a Slite API key, made under Settings > API in
Slite. `apiKeyCommand` is a command that prints the key — the example reads
it from the macOS keychain — so the key itself is never written in
`config.json`. Without it, the driver reads the key from the `SLITE_API_KEY`
environment variable. A key Slite refuses shows in the panel as a request
to sign in, with what to do.

`settings` also takes `pollSeconds`: how often the driver asks Slite what
changed, every minute unless set; `0` never asks.

## What is shown

The workspace's channels are the top of the tree, with their notes under
them and nested notes under those. A note with notes under it is both read
and opened.

A note reads as its Markdown. What Slite knows about it beyond its text —
its review state, when it was last edited, its address in Slite, and the
columns of a collection's row — heads it as a table. A link to another note
of the same workspace opens that note in Arto; a link to another workspace
opens in the browser.

Typing in the palette searches the whole workspace, through Slite's own
search.

An edit made in Slite reaches Arto at the next time the driver asks, which
can be a few minutes later: Slite's search, which the driver asks, takes a
while to see an edit. A note deleted in Slite stays in the tree until the
mount is reloaded.

## What is not shown

- Notes shared with the reader alone, whose channel the reader cannot see.
- Images that are not addressed by a full URL.
