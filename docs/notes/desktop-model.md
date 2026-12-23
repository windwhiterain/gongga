# desktop/model.rs

## A drawing copy, not another client

`Model` decodes the typed render wire (`client::render_wire`) and keeps only what
the native window draws. Each window's run lives in its own `Window` (a `Vec<Entry>`
plus a key index), so a streaming delta finds its entry by key in O(1) and a virtual
row keeps its identity when a page lands above it. Every entry has a stable `key`:
the wire's own key for a block or call, `line-<n>` for an unkeyed live line, or
`past-<n>` for a page line the wire left unkeyed.

An `Entry` keeps what the wire said it is, never a flattened string: its `LineKind`,
its parsed document `rows` and `code_blocks`, its tool-call `Head`, and the raw `text`
a stream or a plain line carries. The view draws `rows` when present and falls back
to `text`. `Entry::summary_rows` mirrors TUI `summary_rows`: reasoning folds to its
first and last non-empty lines, inject to its first non-empty line, tool output to
its tag, and calls to `Head::summary`. `foldable` is `kind.folds() || head.is_some()`
and `folded` is `done && foldable()`.

Live streams (`apply_stream`) append deltas by key and seal on `done`. Assistant
streams are skipped because assistant bodies travel as `Document` rows
(`apply_document`), which replace `rows` by key rather than appending a second copy.
A `Relabel` replaces `tag` and `kind` without touching `text`; `Rewrite` replaces
`text` of an unsealed entry. `seal_entry` removes ghost tool results (a `t:` result
that never became `ToolOutput`/`ToolError` and is not a `cmd-row:` command result).

`Insert` places a client-ordered page before the canonical transcript index
`before`; index-zero live entries stay after it. `Trim` keeps only indexed entries
in the client's closed interval `[lo, hi]`. `Replace`, `Forget`, `Clear` and `Repoint`
remove or replace the run they name. The Desktop never counts history objects to
choose an anchor.

The model does not dial, persist, paginate or decide command meaning. Those remain
with `gongga-client`, as they are for the TUI. A native control sends a `UiIntent` and
draws the resulting frames rather than adding a second semantics layer here.

`Effect` returns input- or lifecycle-related frames to `state.rs`:
`Completion` (applied through `client::complete::Completion::apply` only when its
line and UTF-8 byte cursor still match the draft), `Draft` (applied by `state.rs`
only when the local draft is empty), `RefreshCompletion`, `Evolve`
(staged client binary swap, see `desktop-pipe.md`), `BadFrame` and `None`. Layout
frames publish session rows, shown windows, command window, sticky session and
quota rows used by the native controls.
