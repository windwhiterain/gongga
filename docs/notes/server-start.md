# A start, and what is allowed to be in front of the port

`gongga_server::run` does one thing in order, and the order is the whole latency a
window feels: every step before `net::bind_address` is time a client spends dialling a
port nobody is listening on.

## The order, and why each step is where it is

```
ship validate  read HEAD, loose/packed refs and the working-tree ship.toml;
              require the current protocol and declared paths. No Git, writes or network.
config        config.toml read; the roster file read. No script is joined here --
              unless the file cannot place the model, and then it is, on purpose:
              a home whose default model only a script names has no other answer.
home lock     one server per home, before the db is opened.
migrate       the db is brought forward before anything opens it, using the content
              validation already made readable.
prompts       templates from this config, over the pin.
store         the db.
...           shell command, scripts, tools, subscriptions, dispatch, repair, sweep.
bind          the port answers. Everything above is what a client waits for.
--- behind the port ---
agents::start      the community clone's fetch + rebase, on its own thread.
ship::update       adopt/clone if needed, point origin, fetch, settle and tidy on its
                   own thread; the validated server never joins it.
(model scripts)    spawned by the roster read; their models merge in and bump a
                   generation, which is what republishes the roster.
```

If `ship validate` fails, startup calls `ship::update` synchronously and validates again.
That is the one wait a window can pay: a missing checkout, a checkout on the wrong
commit, or a checkout with no protocol this build can read may be recoverable, and there
is no config to read until it is. If update cannot make validation pass, the start
refuses. A valid checkout never waits for the network.

Measured on 2026-11-14, live home (`~/.gongga`, 233 MB db, 14 providers), on the
build that moved the content fetch behind the port:

| | before | after |
| --- | --- | --- |
| process → `listening` | 10.3 s | 1.8 s |
| content fetch finishes | in front of the port | +4.7 s, behind it |
| community sync finishes | +3.1 s in front of the port | +4.3 s, behind it |

## The invariant

**A validated window never waits for a network.** The content repository, the community
clone and the provider scripts are all network work. `ship::update` and `agents::start`
run on their own threads behind the port; provider scripts start with the roster read.
None of them refuses an already validated start when it fails: an offline machine starts
in the same time as an online one and says in one warning what it could not refresh.

The only synchronous update is validation recovery. It is not a hidden network wait: the
current checkout cannot serve this build, so the server cannot read its config until the
update has either recovered it or refused.

## What update does

It adopts or clones the checkout, applies the configured origin, fetches and rebases,
resolves the readable commit again, settles the working tree, tidies old copies and
replaces `ship::content`. Content is live tracked (SPEC: `ALL Config File Must Be Live
Tracked`), so the moved checkout is what later readers open. `ship::content` is an
`RwLock`: one call gets one `Content`, and no reader holds a reference into state another
thread may replace.

## The other half: the client's poll window

The server being fast is only half of "connected". `crates/client/src/runtime.rs` polls
at `POLL_INTERVAL` (250 ms) from the first dial and never grows the wait. A cold start
used to take 10 s, and a client that fell into an uncapped ladder could saturate
`Duration::MAX` before the server was ready and stop dialling for good. A fixed cadence
connects on the first poll after the server listens, however long that takes.
