# Manage local translation as a lens processor

Status: Superseded by [Run managed models through the Built-in lens runner](./20261209-run-managed-models-through-the-built-in-lens-runner.md)

## Context

A translation recipe becomes a prompt for an external agent. Readers who
want offline translation must first install and configure a model server.
Translation-specific models also need structured language settings and
inputs smaller than a complete Markdown document.

## Decision

Arto manages local translation as a lens processor. It owns model acquisition
and execution, while the existing lens workflow owns where answers appear,
which answers are retained and when they are regenerated.

## Alternatives considered

- Require an external server for every local model. This keeps acquisition
  outside Arto but leaves the setup cost with every reader.
- Add a separate translation feature with its own display and saved answers.
  This duplicates the reading workflow already provided by lenses.

## Consequences

- Model resources are shared across lenses and windows.
- Translation has structured settings and preprocessing of its own.
- Existing agent and command lenses remain usable without migration.
