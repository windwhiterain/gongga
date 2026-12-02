# TUI external copy: terminal escape residue

Observed: selecting a long TUI body and copying it out carries bracket/slash/digit
fragments. Ratatui drops the ESC grapheme but draws the rest of a raw ANSI sequence
such as `[31m` as ordinary cells.

Plan: strip terminal controls at the client pipe boundary, preserving printable
text, newlines and tabs. The stripper is streaming because one escape sequence may
arrive in several deltas. Historical pages and tool heads take the same path.

Verification: existing client/TUI tests pass (17). The real ConPTY harness sent ESC
and `[31m` in separate deltas; the grid contained `CLEAN_RED` and neither residue.
Build, format, layout, skill and ship gates pass. The repository-wide comment gate
is already red; the new module is clean, and `client/main.rs` has the same two
pre-existing violations as main. Machine-readable result:
`.dev/verify/*-tui-copy-ansi.json`.
