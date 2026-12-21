<div align="center">
  <img src="cover.png" alt="Gongga Harness" width="320">
  <h1>Gongga Harness</h1>
</div>



## Features

- Powerful prefix cache planning argirithm.
- Carefully designed live compact machanism to save your token and keep agent focus.
- Everything is skill, even compact context, spawn subagent, read_image.
  - Skills give scripts, so agents can nest, chain them arbiarily.
- Tool call is mapped generally to any command to avoid shell escape hell.
- Agents can do whatever user can do to the harness even where themself live.
- Fully async tool call with with any shell installed, persistant or one-time.
- Auto image reference replacement, so that agent can create arbitary tool return any contents with images embedded, no need seperate `read_image` tool call.
- Heir based context compact, new session can ask mentor session about the history.
- Infinite forward compatibility via chain of migraters.
- Hot reload like restart, auto continue interripted session, auto detach and re-adop jobs, covinent for long running agents and self-evolving.
- Server watchdog auto restart server if crashed.
- Monitor session auto wakened to fix the harness when any session report an error.
- Git managed configuration.
- Streaming LLM reqwest optimized for minimal allocation.
- Large too_result save to file for agents to grep instead of directly return.
- Minimal server client traffic for cloud agent.
- Model pool with iter "flash/pro/sota/test", auto sample model based on quota remain, so agents spawn agents without need to care about quota.
- Seamless remote workspace in unified path space with just ssh.
- Auto dreaming(manage documentation) and compact when the cache is nearing cold.
- Schedule tasks even when computer asleep.
- Dangerouse shell code detection so agent won't delete your home by accident.

### Quality of Life

- Message/notice/interruption will wake the waiting agent immediately, turn the waited process into background.
- Provider quota update in realtime.
- Reasoning abstraction show both first line and second line so you know the reaction of the agents, and what it gonna do.
- Vscode terminal compatible.
- Worktree management: session auto create its own worktree bound to its lifetime, display worktree merged/dirty in session UI.
- Stable message UI so streaming won't interrupt your inspection of history.
- Seperate streaming widget so you can inspect history and streaming at the same time.

## Environment requirement

- python, uv (package manager)
- git
- Github access

## Install

### Cargo (package manager)

```sh
cargo install --git https://github.com/windwhiterain/gongga.git gongga-bundle
gongga tui
```

### LocalBuild
```sh
mbx install --path crates/bundle --force
gongga tui
```

### Optional native desktop

The Rune desktop is opt-in, so the ordinary build keeps the TUI's compile cost:

```sh
mbx build -p gongga-bundle --features desktop
target/debug/gongga.exe desktop
```

To run the desktop directly during development, including the client-only flag:

```sh
mbx run -p gongga-desktop -- --client_only
```

The desktop starts `gongga-client` directly over a pipe. It adds no HTTP or
WebSocket server; the default `gongga` / `gongga tui` entry remains the TUI.

## Use
type this command in the tui to create your fist session:
```tui
/new_session{"id":"hello_world", "config":{"model_config":{"model":{"model":"minicpm5-2B","provider":"gongga-official"}}}}
```
