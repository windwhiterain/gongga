# The recent list was a roster order, and it turned over on every reload

The operator's report: a relay's dynamically discovered models (`opencode-go`, rows
a `models_script` adds) were chosen again and again and never came to the front of
the completion. The guess was that the order counted uses. It never counted: the
order is places, one per use, newest first -- and two things kept the completion
from ever showing that order.

## What was wrong

**1. A remembered candidate kept the source's own place.** `catalog::values`
promoted a remembered value by hunting it in the source list and rewriting that
item's rank in place:

    let item = &mut listed[at];
    item.rank = rank;

The rank changed, the position did not, and the final `sort_by_key(rank)` is
stable. So every remembered value that the source also names -- sessions, models, a
static list -- shared one rank and stood in the source's order. A roster lists its
file order, with the scripted rows last: a chosen model was `recent` and still sat
behind every earlier model. The session list hid this because the server lists
sessions newest first, so source order happened to be use order for it.

**2. `Used::load` read the file the wrong way round.** `client.toml` states each
kind newest first, and a place grows with each use: `remember` hands out the next
number. Reading the pairs in file order therefore gave the *newest* the *lowest*
place, so each reload turned the list over. That is why the effect looked like a
count that had not accumulated yet: the value just used came back last.

## The fix

- `values` takes a promoted candidate out of `listed` and pushes it into the list
  that stands ahead of the source, in the order `remembered` gave it (sticky, then
  newest first). The source's candidates that nobody remembers still follow in
  their own order.
- `Used::load` walks the pairs backwards, so the last one read -- the newest -- takes
  the highest place.

## How it was checked

An isolated home and roster with one static provider carrying `m-one`, `m-two`,
`m-three`, one server, and a real `gongga-client --client_only` asked with `complete`
intents. The window uses `m-one`, then `m-two`, then `m-three`; the same client home
is then opened by a second client process (a restart) and asked again.

- before: `['m-three', 'm-one', 'm-two']` as `['sticky', 'recent', 'recent']` -- in
  both lifetimes; the file itself was `m-three, m-two, m-one`.
- after: `['m-three', 'm-two', 'm-one']` in the lifetime and after the restart.

`scripts/sticky_complete_selftest.sh` (31 checks) passes on the fixed build.
