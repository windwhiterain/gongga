# TUI input latency under event load

Status: repaired and verified.

The live TUI remains connected and the server accepts commands in milliseconds.
Raw Windows console input contains each submitted character once, so the visible
duplication is not a second `send_message`. The client event loop was the remaining
confirmed source of input latency: after decoding one event it synchronously
drained up to 64 more messages (or 256 KiB) before returning to the biased
`select!` that reads the keyboard.

The repair makes one decoded message one loop step. The next select gives a queued
key priority over another event, while the transport receive window is still
returned one collected message at a time. No event or input is dropped.

The real `input-priority` TUI scenario creates two sessions, streams main, types a
peer command during that stream, and sees both answers. The server accepted the
two messages in 8.4365ms and 9.015ms. The scenario is recorded in
`scripts/tui_live_scenarios.py`.

An experimental IME screen-buffer repaint was discarded: the real-console probe
could not prove that its injected pixels and the TUI's alternate screen used the
same buffer, so it was not a sound verification.
