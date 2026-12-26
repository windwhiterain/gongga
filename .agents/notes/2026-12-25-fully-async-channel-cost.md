# Fully async: cmd async true/false split and the cost of channelizing every tool call (2026-12-25)

User asked: "现在cmd分为async true|false 两种，对于非async cmd， 不使用channel系统来减少消耗。那么这个设计有必要吗？把所有toolcall都channel化性能会有多大影响？"

## What exists today

- SPEC has no `Cmd.async` field. The only async mark in the tree is a package skill's
  `schema.json` entry `"async": true` (written from `inspect.iscoroutinefunction` by
  `ship/skills/gongga/schemas.py`). `commands::skill_command` refuses a marked call and
  names the `exec` door (`bin="gongga_cli"`); `gongga_cli.py` runs the coroutine in its
  own process. Everything else answers through the ordinary in-process command path.
- A normal command call is awaited inside the turn: `commands::dispatch` wraps every
  command not in `OWN_CLOCK` in `COMMAND_TIMEOUT` = 120 s; a command has only its own
  answer (no way to answer later). A channel is the one thing that holds a wait across
  a return: `exec` -> `Channels::start` -> a `<home>/channels/ch-<uuid>/` directory
  (`cmd,in,out,err,status`), a per-channel `gongga-relay.exe` process whose loop sleeps
  50 ms (`crates/relay/src/relay.rs` POLL), and the server's `talk` loop at 25 ms
  (`crates/server/src/tools/channel.rs` LOOK). It also owns streamed output, `wait`
  returning `exit: null`, the wait flag/watcher notice, `del_channel`, and survival
  across a server restart.
- So "async" != "channel". A server-side asynchronous command (e.g. the proposed
  evolve stage/swap) can be a spawned task plus a `deliver_injected` notice with no
  channel and no relay. The channel is for a program you can speak to again, not a
  general answer-later mechanism.

## Measured (one throwaway home, build 15b41076, HTTP /cmd wall time)

`.dev/verify/15b41076-fully-async-channel-cost.json`, script `.dev/fully-async/measure_channel_cost.py`:

| scenario | n | median ms |
| --- | ---: | ---: |
| ls_session (native server cmd, HTTP baseline) | 20 | 1.1 |
| gongga_cli tool, direct (HTTP /cmd, includes dispatch catalog cost) | 20 | 195.0 |
| exec channel, bin=gongga_cli, ls_session | 20 | 676.1 (reported waited 451.5) |
| exec channel, bin=bash, echo hi | 10 | 368.1 (reported waited 63.5) |
| exec channel, bin=bash, wait=0 (start only) | 10 | 303.2 |

Reading: the channel floor is ~108 ms above the non-channel non-native dispatch
baseline (303 vs 195), then each wait adds the 25/50 ms polling quantisation (63.5 ms
for bash echo) and, for gongga_cli, the uv+Python startup (waited 451.5 ms). Against
the 1.1 ms native command the total is ~300x. The live home's `events` had 400 turns
with tool_call rows: median 38 calls, p90 252, max 1106 - so all-channel would add
~11 s median / ~76 s p90 per turn at the cheapest 0.3 s each, and much more on the
gongga_cli route.

## Verdict

- The sync command path is the default and should stay so. Do not channelize all
  tool calls. Do not invent a general cmd-level `async true/false` split: the useful
  split is the answer contract (immediate answer vs receipt + notice), orthogonal to
  whether work runs in-process or in a channel.
- Channel only for calls that need the process handle (exec/Program). A long-running
  server task needs no channel: spawn a task, deliver a notice.
