# Structured source reading

## Requirement

`read` returns source declarations by default for Rust and Python. Every symbol
carries its exact signature, attached documentation comment, and source line
span. Explicit text paging keeps the existing raw-text contract.

## Design

- `view="auto"` is the default. Recognized source files use a syntax parser;
  directories, unknown files, parse failures, and explicit text paging keep the
  existing answer.
- `view="symbols"` requests a declaration view and `view="text"` requests the
  original page. Nonzero `offset` or `limit` selects text so paging never silently
  changes meaning.
- Rust uses tree-sitter through the shipped uv environment. It parses syntax
  only: no cargo, rustdoc, build scripts, or target-directory writes.
- Python uses the standard library `ast` module and does not execute the file.
- Signatures and documentation are exact source slices. Function bodies are not
  included. Ranges are zero-based, half-open, and use the same line coordinates
  as `read.offset`.
- A parser failure is reported and falls back to text; an empty declaration list
  is not treated as proof that a nonempty file has no content.

- The harness Python runtime lives in `skills/harness-python`; the `file`
  skill owns only file operations, declaration extraction, and tree-sitter.
- The default runner selects a target skill's `pyproject.toml` when present and
  falls back to the shared runtime project otherwise. Content protocol 31 keeps
  older builds from installing a skill whose dependencies they cannot see.
- Tree-sitter 0.23.2/0.26.1/0.27.0 and tree-sitter-rust 0.24.2 are selected by
  Python version in `skills/file/uv.lock`; the project still supports Python 3.9.

## Observations

- `uv run --project ship/skills/file` exited 0 and imported both parser wheels.
- `crates/server/src/tools/mod.rs`: 111 Rust symbols, 65 with doc comments.
- Multiline Rust and async Python signatures excluded bodies and kept exact
  docstring text; module inner docs did not leak onto the first function.
- Nonzero paging and `view="text"` returned raw text; invalid Rust/Python fell
  back in auto mode and were refused in explicit symbol mode.
- The content WIP was rebased onto ship `b180c12` (protocol 30).

## Remaining verification

- Parse this repository's Rust and Python sources and inspect representative
  functions, methods, structs, enums, traits, impl items, classes, and nested
  definitions.
- Compare every returned line span with the source and verify signatures contain
  no function body.
- Exercise explicit text paging, unknown extensions, invalid Rust, and invalid
  Python.
- Run the repository gates affected by content and schema changes.

## Final verification

- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0, 13 skills.
- `cargo build`: exit 0.
- `bash scripts/handoff_selftest.sh`: exit 0 after correcting the moved
  contract path; all seven tests passed.
- `bash scripts/ship.sh -m ...`: exit 0, pushed `0e5d116` to ship `main`.
- `bash scripts/ship.sh --check`: exit 0, content/build protocol 30.

## Runtime split verification

- `harness-python` owns the contract, client, CLI, path space, types, and schema
  publisher; `file` owns only file operations and tree-sitter.
- Both `uv run --project ship/skills/file` and
  `uv run --project ship/skills/harness-python` exited 0.
- `cargo build`: exit 0 with the per-skill runner.
- `bash scripts/skill_call_selftest.sh`: exit 0, six real-process scenarios.
- `bash scripts/handoff_selftest.sh`: exit 0, all seven tests passed.
- `bash scripts/ship.sh --check`: exit 0, content/build protocol 31.
- Published content: `f6a2fb0` on ship `main`.
