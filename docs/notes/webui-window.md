# webui/window.rs

One WebSocket attach is one window: it owns one `gongga-client` child, and the host
relays JSON Lines both ways verbatim. It parses no frame, which is what keeps it from
drifting off the wire.

## attach()

The newest page wins, and a reload has to work:

1. `kick()` bumps the epoch, which the attached window is watching;
2. this attach then waits for the window mutex, which the attached window holds until
   its child has ended and its socket is closed;
3. if another attach bumped the epoch while this one waited, this one is already
   superseded and closes its own socket instead of running.

Asking first and waiting second is the whole trick: without step 1 the mutex would wait
for a window that is still reading, and without step 2 the new child would start on a
client home whose `client.lock` is still held.

## run()

Selects over four inputs: this process leaving (`shutdown`), a newer page (`epoch`), the
child's stdout lines (frames to the page) and the page's messages (intents to the
child's stdin). One WebSocket message is one intent line, so it is written with a
trailing newline and flushed at once.

## While leaving

stdin is dropped, which is the window leaving (`docs/notes/client-pipe.md`); a drain
task keeps reading stdout so the child's writer never blocks on a full pipe; the close
frame says why the page is losing its window; and the child is waited for, so the mutex
is only released once `client.lock` is free.

## tail()

The close reason when the client died without a word: the last non-empty line of
`<client-home>/client.log`, cut to the close frame's limit on a character boundary.
