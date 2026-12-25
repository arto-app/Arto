# Run managed models through the Built-in lens runner

Status: Accepted; supersedes [Manage local translation as a lens processor](./20261209-manage-local-translation-as-a-lens-processor.md)

## Context

Local translation introduced model acquisition and GPU inference. Making those resources translation-specific prevents other lenses from using them and makes a platform's GPU API look like a separate destination.

## Decision

Run managed models through the Built-in lens runner. Translation is a preset selecting a model and its translation settings. Presets offer acquisition of their required models through shared model management; the inference backend is selected for the platform.

## Alternatives considered

- Keep a separate translation runner. This duplicates model ownership when another task needs local inference.
- Name runners after Metal, WebGPU or another GPU API. These are execution mechanisms, rather than destinations the reader needs to choose between.

## Consequences

- Ordinary lenses can use local chat models through the same destination as translation.
- Model files and loaded inference resources are shared across lenses.
- Adding or removing a preset does not acquire or delete a model implicitly.
