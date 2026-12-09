# Reading Slite

`arto-driver-slite` is a driver that brings a Slite workspace into Arto, read
only. Arto never writes to the workspace.

## Mounting a workspace

In Preferences, open Drivers, choose **Slite driver** and **Add driver**.
Name the connection, enter an API key made under Settings > API in Slite,
and save the key. **Test connection** checks that the workspace can be
read. The driver is included in Arto; no separate installation is needed.

Keys saved here live in the system's credential store, not in
`config.json`. The same page can replace or remove a key and remove a
driver. Removing a driver also removes its stored key. Configuration
changes reach the panel without restarting Arto.

A mount can also be written in `config.json` (see
[Configuration](./configuration.md)):

```json
{
  "mounts": [
    {
      "id": "acme",
      "label": "Acme Slite",
      "driver": "slite",
      "settings": {
        "apiKeyCommand": ["security", "find-generic-password", "-s", "slite", "-w"]
      }
    }
  ]
}
```

`apiKeyCommand` is a command that prints the key — the example reads
it from the macOS keychain — so the key itself is never written in
`config.json`. Without it, the included driver uses the key saved through
Preferences, falling back to `SLITE_API_KEY`. The separately installed
`arto-driver-slite` also works as a mount's `command` and uses
`apiKeyCommand` or `SLITE_API_KEY`. A key Slite refuses shows in the panel as a request
to sign in, with what to do.

`settings` also takes `pollSeconds`: how often the driver asks Slite what
changed, every minute unless set; `0` never asks.

## What is shown

The workspace's channels are the top of the tree, with their notes under
them and nested notes under those. A note with notes under it is both read
and opened.

A note reads as its Markdown. What Slite knows about it beyond its text —
its creation and update times, review state and review owner, its address
in Slite, and the columns of a collection's row — heads it as a table.
Review owners are named when their profiles can be read; their IDs remain
available when a profile cannot be read. A link to another note
of the same workspace opens that note in Arto; a link to another workspace
opens in the browser.

A collection reads as a table of its records and their column values,
with each record linked to its document. Ordinary pages show their child
documents as compact links after the body, including pages with no body
text. Both use the same child order as the sidebar.

Typing in the palette searches the whole workspace, through Slite's own
search.

An edit made in Slite reaches Arto at the next time the driver asks, which
can be a few minutes later: Slite's search, which the driver asks, takes a
while to see an edit. A note deleted in Slite stays in the tree until the
mount is reloaded.

## What is not shown

- The document's creator or last editor: Slite's public API does not return them.
- Notes shared with the reader alone, whose channel the reader cannot see.
- Images that are not addressed by a full URL.
