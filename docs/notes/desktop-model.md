# desktop/model.rs

## A drawing copy, not another client

`Model` decodes the typed render wire and keeps only what the native window draws:
entries, session names, status, server label and the sticky session. Streams,
documents, tool calls, rewrites and relabels update entries by key; older and newer
pages keep their published order; replace, drop, forget, clear and repoint remove
or replace the state they name.

The model does not dial, persist, paginate or decide command meaning. Those remain
with `gongga-client`, as they are for the TUI. A future native control sends a
`UiIntent` and draws the resulting frames rather than adding a second semantics
layer here.

`Effect::Completion` and `Effect::Draft` return input-related frames to the window;
the model does not mutate the composer. Layout frames publish the session rows,
shown windows, command window and quota rows used by the native controls.
