# Install drivers as extensions from their own releases

Status: Accepted; supersedes [Include Slite with Arto as a separate driver process](./20261209-include-slite-with-arto-as-a-separate-driver-process.md)

## Context

Including the Slite driver spared its users a command-line setup, but put one
service's code and settings in front of every reader, most of whom do not use
it. Its fixes waited for a release of Arto, and any other service would have
had to be included the same way to be as easy to set up.

## Decision

Arto includes no driver. The reader adds the driver of a service as an
extension, which Arto installs from the releases of the repository the reader
names, once they have accepted that source.

## Alternatives considered

- Keep the driver included but off until enabled. It would still be built,
  released and explained with Arto, and serve one service only.
- Require drivers to be installed outside Arto and configured as a command.
  This brings back the setup step that including the driver removed.
- Install only from a list of extensions Arto's maintainers approve. The list
  would imply a review that nobody carries out, and tie every new driver to
  the maintainers again.

## Consequences

- A driver is released and fixed apart from Arto.
- Every service is set up the same way, and none is shown until it is added.
- The reader decides whom to trust: an extension runs with their permissions,
  and Arto does not vouch for its author.
- Readers of Slite add its extension once after updating Arto.
