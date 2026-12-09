# Coding Standards

## Struct Methods Over Multi-Parameter Free Functions

Group related state and operations into a struct with associated methods so execution and data flow stay legible through types. When helper functions thread shared context, options, or accumulators across multiple parameters, extract a struct (e.g., `Resolver`, `Renderer`) that holds that state and exposes focused methods. Keep free functions small and self-contained (pure transforms with few parameters).

## Error Boundaries

- **Internal library**: Return strongly typed `thiserror` errors carrying enough structure to derive actionable `Hint:` messages.
- **CLI application**: Propagate errors with `anyhow` and downcast domain errors at the boundary to emit `Hint:` lines and exit codes.

## Multi-Field Configuration

Derive `TypedBuilder` for configuration and payload structs with multiple optional or defaulted fields.

## Multi-Line String Literals

Use `indoc!` (paired with raw strings `r#"..."#` when quotes or backslashes appear) for multi-line fixtures, help text, and embedded snippets so indentation stays aligned with surrounding code and escapes are avoided.
