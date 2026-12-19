# Repository Guidelines

## Project Structure

Keep design notes in `docs/`. The current note, `docs/32-byte-nodes.md`, compares two Rust record layouts, `Node16` and `Node32`. It includes example implementations, field maps, and a comparison table. The repository has no standalone source tree, test suite, or asset directory.

## Development and Validation

There is no Cargo manifest, build script, or configured test runner. Use these commands from the repository root to review documentation changes.

- `find docs -name '*.md'` lists design notes.
- `grep -nE 'Node16|Node32' docs/32-byte-nodes.md` locates references to both layouts.
- In a Git checkout, run `git diff --check` to catch whitespace errors in unstaged changes.

Preview the rendered Markdown to check table alignment and code fences. To verify a self-contained Rust example, save it as `/tmp/nodes.rs` and run `rustc --crate-type lib /tmp/nodes.rs -o /tmp/libnodes.rlib`. This evaluates compile-time size assertions.

## Writing and Coding Style

Use lowercase, hyphenated filenames such as `32-byte-nodes.md`. Put Rust examples in fenced `rust` blocks. Use four-space indentation, PascalCase for types, and snake_case for fields and methods. Format standalone examples with `rustfmt`.

## Reviewing Layout Changes

Update the struct, bit ranges, accessors, and comparison table together. State byte order and use half-open ranges such as `bytes 1..8`. Check that masks and shifts agree with those ranges. For inline UTF-8, check values at the byte limit and one byte above it. Include a multibyte character to distinguish byte length from character count.

## Commits and Pull Requests

Git history is unavailable in this workspace. Use a short imperative subject such as `Clarify Node16 attribute overflow`. In the pull request, summarize the design trade-off, link related issues when applicable, and list the examples or boundary cases you checked.
