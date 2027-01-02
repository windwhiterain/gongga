# TUI copy: sanitizer disconnected by the frame refactor

`f4aa3ef0` added streaming terminal-control stripping at the client pipe boundary.
The later `Frame`/journal refactor left `terminal_text.rs` in place but removed every
call from `PipeSink`, so raw CSI sequences reached Ratatui again. The current
bundle payload reproduces `[13;28;13;1;0;1_` residue; the pre-refactor fixed binary
removes the same bytes.

Reconnect the existing streaming sanitizer to the current `Frame` pipe, including
historical `Call`/`Line`/`Block` rows. Community references confirm the design:
`anstream::StripStream` and `strip-ansi-escapes::Writer` both keep parser state
across writes for the same reason.

Verification: the current payload reproduces the residue; the reconnected binary
removes the exact split `CSI _` sequence in the ConPTY harness. Scoped client/TUI
tests pass (15). Format, layout, skill and ship gates pass. Full `cargo build` remains
blocked by the pre-existing `crates/tui/examples/frame_cost.rs` type mismatch, and
`client/main.rs` has the same two comment violations as main.
