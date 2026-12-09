# review-plz

Render agent-authored review comments and code context into Rust-diagnostic-style views for human review.

## CLI Design

Make the CLI **predictable** and agent-first (reference: `gh`, `jj`, `rex`):

- **Consistent grammar**: Uniform subcommand hierarchy and shared flag names across commands (`--format`, `--color`, `--root`, `--input`).
- **Pipe-friendly**: Run non-interactively by default; write primary output to stdout and diagnostics/warnings to stderr; default to plain text when stdout is not a TTY (`--color auto`).
- **Self-documenting**: Include concrete examples in every `--help` and expose machine-readable contracts (`schema`) so agents discover input shapes directly.
- **Actionable errors**: Use distinct exit codes (usage vs. runtime) and attach `Hint:` lines stating how to fix the invocation or input.

## Workflow

- **Coding standards**: Read [CODING_STANDARDS.md](CODING_STANDARDS.md) when writing or reviewing code.
- **Dogfood**: Use `review-plz` to review changes to this repo as soon as the binary is runnable.
