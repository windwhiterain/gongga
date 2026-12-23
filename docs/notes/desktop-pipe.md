# desktop/pipe.rs

## One owner thread, one client at a time

The window holds a `pipe::Client` handle with three channels: `frames` (std
receiver of raw stdout lines and end events) and unbounded Tokio senders `intents`
and `restart`. `pipe::start` spawns one owner thread that builds a
`new_current_thread` Tokio runtime and runs `run`. No frame is parsed on this
thread: `Model` decodes the typed `RenderMessage` on the UI side, so a new wire
variant is a compile error there rather than a silently ignored string in the host.

`run` loops over sequential `gongga-client` children. For each child it awaits
`tokio::select!` over four events:

- next stdout line: sent as `Event::Frame(line)` over the std channel, then Rune's
  `Waker` is called so the window wakes to drain frames;
- next `UiIntent`: encoded with `encode_intent` and written plus flushed as one JSON
  line to the child's stdin (`UiIntent::Quit` closes the loop after flushing);
- next restart spec from `restart_client(binary, server_bin)`: breaks with
  `Stop::Restart`;
- child exit (`process.wait()`): sends `Event::Ended(reason)`, wakes the UI and
  breaks with `Stop::Exited` (the loop ends without spawning a successor).

## Invariants

- **Reap before spawn.** Between children the loop drops `lines` and `input`,
  then awaits `process.wait()` if the child was not already reaped. A successor is
  spawned only after the previous child has exited and its handle is gone, so
  `client.lock` in the client home is never contested by two clients.
- **Drop of the pipe handle ends the child.** When the window closes, `frames`
  receiver drops (or `intents` sender drops): a failed `frames.send`, a closed
  `intents` channel or a failed stdin write breaks with `Stop::Reap`, which drops
  stdin and awaits the child. `Child` also carries `kill_on_drop(true)`.
- **First client uses `client::child::spawn`.** Later children use
  `client::child::spawn_program` with the staged binary and `server_bin` named by
  `UiEvolve`. `state.rs` triggers `restart_client` on `Effect::Evolve` only when the
  staged client file still exists, then clears model windows and clocks so the new
  client refills from greeting.
- **No frame limits.** The std frame channel and Tokio intent channel are unbounded
  because a rendering backpressure policy belongs to the model, not to transport.
