# TUI hidden-session render filtering

Status: repaired and verified.

The live TUI shows one or two of 286 sessions, but the client still serializes
every session's events and the TUI journals and redraws them. The previous
per-event loop repair amplified this into severe message-update lag.

The repair restores burst coalescing and filters per-session render frames at
the client pipe boundary. Hidden-session events remain in the client's SQLite
copy; showing a session refills it from that copy. Control frames and the command
window remain visible. The user approved this change to the render scope.

The real-process selftest starts twelve hidden streaming sessions plus main.
Before show it observes zero hidden frames; after showing one hidden session it
receives its refill/live frames. The visible two-session `input-priority` scenario
also passes with both answers on screen.
