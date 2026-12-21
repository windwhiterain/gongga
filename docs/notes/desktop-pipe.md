# desktop/pipe.rs

## One child, two asynchronous streams

The pipe thread starts `client::child::spawn` before creating its Tokio runtime.
The child therefore exists as soon as the thread is scheduled, and a runtime setup
failure still drops the child's `kill_on_drop` handle.

A Tokio task reads stdout lines into an unbounded std channel and calls Rune's
`Waker` after each frame. Another task writes one encoded `UiIntent` and one newline
per message, flushing each intent. The parent task waits for the child; ending the
child aborts the writer and joins the reader.

The std channel is unbounded because a rendering backpressure policy belongs to the
model, not to the transport. No frame is parsed here: the model decodes the typed
`RenderMessage`, so a new wire variant is a compile error there rather than a
silently ignored string in the host.
