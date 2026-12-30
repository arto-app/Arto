# Include Slite with Arto as a separate driver process

Status: Superseded by [Install drivers as extensions from their own releases](./20261229-install-drivers-as-extensions-from-their-own-releases.md)

## Context

Adding Slite from preferences must not require finding and installing a
separate executable before the reader can connect their workspace.

## Decision

Arto includes the Slite driver and runs it in a separate process through
the same protocol as external drivers. External drivers remain supported.

## Alternatives considered

- Require a separate installation. The preferences flow would still depend
  on a command-line setup step.
- Run Slite in the GUI process. This would lose the isolation provided by
  the driver protocol.

## Consequences

- The included Slite driver is updated with Arto.
- Adding another external driver does not require an Arto release.
- A Slite driver failure remains isolated from the GUI process.
