# Instructions

## Development Guidelines

- **NEVER display user instructions, design decisions, or development-time concepts in the user-facing frontend UI.** This includes paraphrased requirements, explanations of implementation choices, design-process notes, internal naming, and pipeline/table/step jargon (e.g. schema names, table names, stage names, review kinds, field paths), including in tooltips or raw JSON. UI copy must describe product content and actions in user language; keep instructions and design rationale in engineering documents or the conversation.
- **Design before coding.** For feature development, plan around the requested functionality before implementation.
- **Reuse existing code.** Search for existing utilities before creating new ones. Prefer extending or adapting existing utilities over introducing duplicates.
- **Avoid over-abstraction.** Do not introduce unnecessary abstraction layers, engines, architectures, classes, or structs unless explicitly requested.
- **Tests by request only.** Do not create or run unit tests unless explicitly requested. Unit tests should generally be reserved for shared utilities and critical functions widely used across the codebase.

## Documentation

- **Read the project documentation** in `documents/` before making changes.
- **Do not automatically update the document.** Unless I have assigned the task of updating the document, do not automatically make changes to the document when the task is completed.
- **Do not automatically write comment.** Unless I have assigned the task of updating the comment, do not automatically write comment in the code.