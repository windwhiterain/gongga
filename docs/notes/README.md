# docs/notes

The reasoning behind the comments in `crates/`, one file per source file.

`comments-check` holds a comment to 120 characters: the first line states the claim,
and only an `# Invariant` or `# Safety` section may add to it. Everything that
used to sit in a paragraph next to the code — why this shape, what was tried and
rejected, which bug it fixed — lives here instead, in the order the comments
appear in the file. A code comment that needs the argument points at the note,
as in `See docs/notes/server-store.md.`

This directory is prose, not a contract: `SPEC.md` and `DESIGN.md` are the
sources of truth. Where a note and the code disagree, the code is right and the
note is a bug.

## By task

The index below is by source file: read a note when you edit the file it belongs
to. This one is by task, because the note that holds a hazard is not the file
you are about to touch.

| you are about to | read first |
| --- | --- |
| commit, publish, or ask what shape the three checkouts are in | [`git-workflow.md`](git-workflow.md) |
| run the distribution (`gongga`, `gongga tui`) | [`bundle-main.md`](bundle-main.md) -- it is not a read-only run: pointed at a live home it stops that home's server |
| start, stop or watch a server | [`client-server.md`](client-server.md), [`server-supervise.md`](server-supervise.md), [`server-signal.md`](server-signal.md) |
| write into a home (payload, config, database) | [`server-config.md`](server-config.md), [`server-store.md`](server-store.md) |
| change when the server says the disk is low, or what wakes `@monitor/disk` | [`server-disk.md`](server-disk.md), [`server-monitor.md`](server-monitor.md) |
| change what a client sends or receives | [`client-lib.md`](client-lib.md), [`protocol-lib.md`](protocol-lib.md) |
| change the window | [`tui-lib.md`](tui-lib.md), [`tui-run.md`](tui-run.md) |
| open a second window, or a second client on one home | [`home-lock.md`](home-lock.md) -- one owner per home; a second one is refused, and `--instance` gives it its own |
| rename the client library or add a front-end | `SPEC.md` `## Crate Structure`, [`client-lib.md`](client-lib.md), [`client-child.md`](client-child.md), `.agents/notes/2026-11-07-client-library-and-rpc-layer.md` |
| run the native desktop | [`desktop-main.md`](desktop-main.md), [`desktop-pipe.md`](desktop-pipe.md), [`desktop-model.md`](desktop-model.md) |
| change what the phone page draws, or how it reads the wire | [`webui-web.md`](webui-web.md), [`webui-server.md`](webui-server.md), [`webui-window.md`](webui-window.md) |
| change what crosses the language boundary | [`client-render-wire.md`](client-render-wire.md), [`client-pipe.md`](client-pipe.md), `DESIGN.md` §1 "形态 2" |
| add or change a command a session drives itself with | [`server-commands.md`](server-commands.md), [`server-goal.md`](server-goal.md), [`server-schedule.md`](server-schedule.md), [`server-state.md`](server-state.md) |
| change what the window remembers (`client.toml`) | [`tui-state.md`](tui-state.md), [`tui-command.md`](tui-command.md) |
| change the history outline, its nodes, jumps or key marks | [`history-outline.md`](history-outline.md), [`protocol-message.md`](protocol-message.md) |
| change when a session leaves the live database, or what pins it | [`server-archive.md`](server-archive.md), [`server-store.md`](server-store.md), [`server-config.md`](server-config.md) |

## Naming debt (2026-11-07)

`SPEC.md`'s `## Crate Structure` uses `[client]` for the unit that owns the wire
(and now calls it a binary) and `rpc` for the layer that checks and sends
commands. The crate rename has landed:

- `[client]` = `crates/client` (`gongga-client`), renamed from `crates/link`;
  `[tui]` = `crates/tui`. The `link-*.md` notes became `client-*.md`.
- `rpc` is not a crate: `client::commands`, `Catalog`, `parse_args`, `gongga_cli.py`.
- `[cli]: python` = the content repository's `skills/gongga` package (`gongga.py`,
  `gongga_cli.py`, `gongga_skill.py`), installed into `<home>/ship/skills/gongga`.
  This repository carries none of it: see `server-ship.md`, "plans".
- `cli` was kept where it is a name, not a crate: `gongga-cli` (argv0 and
  command name), the `cli` clap layer word, and `cli-bin-gongga.md`. The window
  state file has had three names: `cli.toml` -> `tui.toml` -> `client.toml`
  (2026-11-07 verdict 5). Historical notes keep the name that was current when
  they were written; current sources use `client.toml` only.
- Still owed: `DESIGN.md` §5's "CLI (command layer)" heading, the historical
  `link` references in `.agents/notes/2026-11-05-*`, `crates/bundle/src/main.rs`,
  and `crates/bundle/build.rs` (only `gongga-server` + `gongga-tui` are built).
- Cleared: `UiIntent` is the only definition of the four gestures;
  `tui::UiEvent` wraps it as `Intent(UiIntent)` or the terminal-only
  `Recomplete`. See `client-render-wire.md`.

## Index

### protocol

| note | source |
| --- | --- |
| [`protocol-lib.md`](protocol-lib.md) | `crates/protocol/src/lib.rs` |
| [`protocol-frame.md`](protocol-frame.md) | `crates/protocol/src/frame.rs` |
| [`protocol-message.md`](protocol-message.md) | `crates/protocol/src/message.rs` |
| [`protocol-reference.md`](protocol-reference.md) | `crates/protocol/src/reference.rs` |
| [`protocol-retry.md`](protocol-retry.md) | `crates/protocol/src/retry.rs` |
| [`protocol-channel.md`](protocol-channel.md) | `crates/protocol/src/channel.rs` |

### skill

| note | source |
| --- | --- |
| [`skill-lib.md`](skill-lib.md) | `crates/skill/src/lib.rs` |
| [`skill-package.md`](skill-package.md) | `crates/skill/src/package.rs`, `ship/skills/gongga/gongga_skill.py` |

### python

The Python files are the content repository's `skills/gongga` package, installed
under `<home>/ship/skills/gongga`; their notes stay here because what they
implement is this server's contract.

| note | source |
| --- | --- |
| [`python-client.md`](python-client.md) | `ship/skills/gongga/gongga.py` |

### console

| note | source |
| --- | --- |
| [`console-lib.md`](console-lib.md) | `crates/console/src/lib.rs` |

### lock

| note | source |
| --- | --- |
| [`home-lock.md`](home-lock.md) | `crates/lock/src/lib.rs` |

### build

| note | source |
| --- | --- |
| [`cargo-config.md`](cargo-config.md) | `.cargo/config.toml` |
| [`bundle-main.md`](bundle-main.md) | `crates/bundle/src/main.rs` |

### server

| note | source |
| --- | --- |
| [`server-lib.md`](server-lib.md) | `crates/server/src/lib.rs` |
| [`server-main.md`](server-main.md) | `crates/server/src/main.rs` |
| [`server-agent.md`](server-agent.md) | `crates/server/src/agent.rs` |
| [`server-agents.md`](server-agents.md) | `crates/server/src/agents.rs` |
| [`server-blobs.md`](server-blobs.md) | `crates/server/src/blobs.rs` |
| [`server-clock.md`](server-clock.md) | `crates/server/src/clock.rs` |
| [`server-commands.md`](server-commands.md) | `crates/server/src/commands.rs` |
| [`server-content-commands.md`](server-content-commands.md) | `crates/server/src/content_commands.rs` |
| [`server-config.md`](server-config.md) | `crates/server/src/config.rs` |
| [`server-diff.md`](server-diff.md) | `crates/server/src/diff.rs` |
| [`server-disk.md`](server-disk.md) | `crates/server/src/disk.rs` |
| [`server-explore.md`](server-explore.md) | `crates/server/src/explore.rs` |
| [`server-instance.md`](server-instance.md) | `crates/server/src/instance.rs` |
| [`server-llm.md`](server-llm.md) | `crates/server/src/llm.rs` |
| [`server-meta.md`](server-meta.md) | `crates/server/src/meta.rs` |
| [`server-net.md`](server-net.md) | `crates/server/src/net.rs` |
| [`server-multimodal.md`](server-multimodal.md) | `crates/server/src/multimodal/pictures.rs` |
| [`server-prefix-cache.md`](server-prefix-cache.md) | `crates/server/src/prefix_cache.rs` |
| [`server-process.md`](server-process.md) | `crates/server/src/process.rs` |
| [`server-prompts.md`](server-prompts.md) | `crates/server/src/prompts.rs` |
| [`server-providers.md`](server-providers.md) | `crates/server/src/providers.rs` |
| [`server-quota.md`](server-quota.md) | `crates/server/src/quota.rs` |
| [`server-monitor.md`](server-monitor.md) | `crates/server/src/monitor.rs` |
| [`server-session.md`](server-session.md) | `crates/server/src/session.rs` |
| [`server-shell-command.md`](server-shell-command.md) | `crates/server/src/shell_command.rs` |
| [`server-retired-python.md`](server-retired-python.md) | `crates/server/src/retired_python.rs` |
| [`server-ship.md`](server-ship.md) | `crates/server/src/ship.rs` |
| [`server-store.md`](server-store.md) | `crates/server/src/store.rs` |
| [`server-state.md`](server-state.md) | `crates/server/src/state.rs`: a skill's own state, the `state` table, and the four state commands |
| [`server-subscriptions.md`](server-subscriptions.md) | `crates/server/src/subscriptions.rs` |
| [`server-schedule.md`](server-schedule.md) | SPEC's `set_schedule`: `crates/server/src/schedule.rs`, the `schedules` table, and the waits a start re-arms |
| [`server-supervise.md`](server-supervise.md) | `crates/server/src/supervise.rs` |
| [`server-tools-mod.md`](server-tools-mod.md) | `crates/server/src/tools/mod.rs` |
| [`server-base64.md`](server-base64.md) | `crates/relay/src/base64.rs` (the server's copy went with it) |
| [`server-remote.md`](server-remote.md) | `crates/server/src/remote/` |
| [`server-tools-bash.md`](server-tools-bash.md) | `crates/server/src/tools/exec.rs` and `tools/spill.rs` (the shell and its output cap) |
| [`server-tools-detached.md`](server-tools-detached.md) | `crates/server/src/tools/detached.rs` |
| [`server-tools-skill.md`](server-tools-skill.md) | `crates/server/src/tools/skill.rs` |
| [`server-skill-env.md`](server-skill-env.md) | `crates/server/src/tools/skill_env.rs` |
| [`server-tools-words.md`](server-tools-words.md) | `crates/server/src/tools/words.rs` |
| [`server-tools-job.md`](server-tools-job.md) | `crates/server/src/tools/job.rs` |
| [`server-transcript.md`](server-transcript.md) | `crates/server/src/transcript.rs` |
| [`server-worktree.md`](server-worktree.md) | `crates/server/src/worktree.rs` |
| [`server-space.md`](server-space.md) | `crates/server/src/space.rs` |
| [`server-anthropic.md`](server-anthropic.md) | `crates/server/src/anthropic.rs` |
| [`server-body.md`](server-body.md) | `crates/server/src/body.rs` |
| [`server-channel.md`](server-channel.md) | `crates/server/src/tools/channel.rs`, and `crates/relay/src/relay.rs` |
| [`server-dream.md`](server-dream.md) | the `dream` session setting (feature prose, no one source file) |
| [`server-goal.md`](server-goal.md) | SPEC's Goal: `crates/server/src/goal.rs`, the `goals` table, and the epilogue that starts the next turn |
| [`server-fork.md`](server-fork.md) | `crates/server/src/fork.rs` |
| [`server-handover.md`](server-handover.md) | the handover, and what the server measures of it |
| [`server-live-compact.md`](server-live-compact.md) | live compaction as the server implements it |
| [`server-migrate.md`](server-migrate.md) | `crates/server/src/migrate.rs` |
| [`server-remotes.md`](server-remotes.md) | `crates/server/src/remotes.rs` |
| [`server-script.md`](server-script.md) | `crates/server/src/script.rs` |
| [`server-start.md`](server-start.md) | a start, and what may stand in front of the port (`main.rs`, `lib.rs`) |
| [`server-tool-cmd.md`](server-tool-cmd.md) | `crates/server/src/tool_cmd.rs` |
| [`server-tools.md`](server-tools.md) | the tool set as a stored row (`crates/server/src/tools/mod.rs`) |
| [`server-tools-python.md`](server-tools-python.md) | `crates/server/src/tools/file.rs` (files are read by a Python driver) |
| [`server-session-config.md`](server-session-config.md) | `crates/server/src/session_config.rs` |

### client

`crates/client` is the client side: one wire client, one command surface, and the
lines a front-end draws. `crates/tui` is one front-end; `client::run` (NullSink, JSON
lines) is another. As of 2026-11-07 `SPEC.md` names this unit `[client]` and calls
it a **binary**: the UI spawns it as a child process over a pipe and its lifetime
is bound to that UI. Only UI <-> client is one-to-one; client <-> server is
many-to-one and may be remote. `rpc` is the layer that checks and sends
commands; `crates/link` was renamed to `crates/client` and the `link-*.md` notes
with it. The binary target is `gongga-client`, started by a UI over pipes; the
library holds the loop it runs.

| note | source |
| --- | --- |
| [`client-lib.md`](client-lib.md) | `crates/client/src/lib.rs` |
| [`client-notice.md`](client-notice.md) | `crates/client/src/notice.rs` (the turn-end toast, raised by the client) |
| [`client-server.md`](client-server.md) | `crates/client/src/server.rs` |
| [`client-child.md`](client-child.md) | `crates/client/src/child.rs` |
| [`client-catalog.md`](client-catalog.md) | `crates/client/src/catalog.rs` |
| [`client-complete.md`](client-complete.md) | `crates/client/src/complete.rs` |
| [`client-commands.md`](client-commands.md) | `crates/client/src/commands.rs` |
| [`client-runtime.md`](client-runtime.md) | `crates/client/src/runtime.rs` |
| [`client-window-input.md`](client-window-input.md) | `crates/client/src/window_input.rs` |
| [`client-window-index.md`](client-window-index.md) | `crates/client/src/window_index.rs` |
| [`client-frame.md`](client-frame.md) | `crates/client/src/frame.rs` |
| [`client-multi-client.md`](client-multi-client.md) | `scripts/multi_client_selftest.sh` (two clients, one server) |
| [`client-frontend.md`](client-frontend.md) | the loop-lifting contract (`crates/client/src/runtime.rs`) |
| [`client-refill.md`](client-refill.md) | `crates/client/src/window_refill.rs` |
| [`client-window-sync.md`](client-window-sync.md) | `crates/client/src/window_sync.rs` |
| [`client-render-wire.md`](client-render-wire.md) | `crates/client/src/render_wire.rs` |
| [`tui-state.md`](tui-state.md) | `crates/client/src/window_state.rs` |
| [`tui-command.md`](tui-command.md) | `crates/client/src/window_command.rs` |
| [`history-outline.md`](history-outline.md) | the history outline: nodes, jumps, key marks (client, server, TUI) |

### server

| note | source |
| --- | --- |
| [`server-session-config.md`](server-session-config.md) | `crates/server/src/session_config.rs` |

### cli (historical name)

| note | source |
| --- | --- |
| [`cli-bin-gongga.md`](cli-bin-gongga.md) | `crates/client/src/lib.rs` (`main`, `run`, `run_once`, `list_commands`); dispatched from `crates/tui/src/main.rs` |

The source path this note was written for, `crates/cli/src/bin/gongga-cli.rs`, no
longer exists. `gongga-cli` survives as a name: `crates/tui/src/main.rs` routes
argv to `client::main` when invoked under that name or given a command.

### tui

| note | source |
| --- | --- |
| [`tui-main.md`](tui-main.md) | `crates/tui/src/main.rs` |
| [`tui-program.md`](tui-program.md) | `crates/tui/src/program.rs` |
| [`tui-lib.md`](tui-lib.md) | `crates/tui/src/lib.rs` |
| [`tui-fold.md`](tui-fold.md) | `crates/tui/src/fold.rs` |
| [`tui-input.md`](tui-input.md) | `crates/tui/src/input.rs` |
| [`tui-log.md`](tui-log.md) | `crates/tui/src/log.rs` |
| [`tui-markdown.md`](tui-markdown.md) | `crates/tui/src/markdown.rs` |
| [`tui-panes.md`](tui-panes.md) | `crates/tui/src/panes.rs` |
| [`tui-pipe.md`](tui-pipe.md) | `crates/tui/src/pipe.rs` (the window as a pipe host) |
| [`tui-render.md`](tui-render.md) | `crates/tui/src/render.rs` |
| [`tui-roster.md`](tui-roster.md) | `crates/client/src/window_roster.rs` (A-2; the TUI re-export was deleted 2026-11-10) |
| [`tui-table.md`](tui-table.md) | `crates/tui/src/table.rs` |
| [`client-tree.md`](client-tree.md) | `crates/client/src/tree.rs` |
| [`tui-run.md`](tui-run.md) | `crates/tui/src/run.rs` |
| [`tui-frame_cost.md`](tui-frame_cost.md) | `crates/tui/examples/frame_cost.rs` |
| [`client-clipboard.md`](client-clipboard.md) | `crates/client/src/clipboard.rs` |
| [`tui-closing.md`](tui-closing.md) | `crates/tui/src/closing.rs` |
| [`tui-cover.md`](tui-cover.md) | `crates/tui/src/cover.rs` |
| [`tui-paste.md`](tui-paste.md) | `crates/tui/src/lib.rs` -- a paste arrives whole |

### desktop

| note | source |
| --- | --- |
| [`desktop-main.md`](desktop-main.md) | `crates/desktop/src/main.rs`, `args.rs`, `state.rs`, `view.rs`, `chrome.rs`, `session_list.rs`, `transcript.rs`, `ink.rs` |
| [`desktop-pipe.md`](desktop-pipe.md) | `crates/desktop/src/pipe.rs` |
| [`desktop-model.md`](desktop-model.md) | `crates/desktop/src/model.rs` |

### webui

| note | source |
| --- | --- |
| [`webui-main.md`](webui-main.md) | `crates/webui/src/main.rs` |
| [`webui-args.md`](webui-args.md) | `crates/webui/src/args.rs` |
| [`webui-token.md`](webui-token.md) | `crates/webui/src/token.rs` |
| [`webui-page.md`](webui-page.md) | `crates/webui/src/page.rs` |
| [`webui-server.md`](webui-server.md) | `crates/webui/src/server.rs` |
| [`webui-window.md`](webui-window.md) | `crates/webui/src/window.rs` |
| [`webui-web.md`](webui-web.md) | `crates/webui/web/` (`index.html`, `style.css`, `app.js`) |

### reference

`docs/reference/` holds what the *providers* define rather than what we chose: the shapes
this server must fit, with sources and fetch dates.

| doc | what it is |
| --- | --- |
| [`../reference/openai-responses.md`](../reference/openai-responses.md) | the Responses API this server speaks |
| [`../reference/prefix-cache.md`](../reference/prefix-cache.md) | cache modes, lifetimes and billing, per vendor |
