<div align="center">
  <img src="cover.png" alt="Gongga Harness" width="320">
  <h1>Gongga Harness</h1>
  <p>opinioned agent harness, for real advanced features</p>
</div>

<div align="center">
  <img src="TUI.png" alt="TUI screen shot">
  <p>TUI screen shot</p>
</div>

## Features

- Powerful prefix cache planning argirithm.
- Carefully designed live compact machanism to save your token and keep agent focus.
- Plugin is standard python project + skill, even compact context, spawn subagent, read_image are.
- Per-session dynamic agentic plugin import/delete.
- Python PTC.
- Tool call is mapped generally to any command to avoid shell escape hell.
- Structured tool result is projected to xml to avoid json escape.
- Agents can do whatever user can do to the harness even where themself live.
- Fully async tool call with with any shell installed, persistant or one-shot.
- Detached shell that can outlive the harness's lifetime, while also managed.
- Auto image reference replacement, so that agent can create arbitary tool return any contents with images embedded, no need seperate `read_image` tool call.
- Heir based context compact, new session can ask mentor session about the history.
- Infinite forward compatibility via chain of migraters.
- Fully agentic self-evolving, hot reload like restart, no human intervention need, auto continue interripted session, auto detach and re-adop jobs, covinent for .
- Server watchdog auto restart server if crashed.
- Monitor session auto wakened to fix the harness when any session report an error.
- Git managed configuration.
- Streaming LLM reqwest optimized for minimal allocation.
- Large too_result save to file for agents to grep instead of directly return.
- Minimal server client traffic for cloud agent.
- Model pool with iter "flash/pro/sota/test", auto sample model based on quota remain, so agents spawn agents without need to care about quota.
- Seamless remote workspace and remote plugin(skill+pyproject) in unified path space with just ssh.
- Auto dreaming(manage documentation) and compact when the cache is nearing cold.
- Schedule tasks even when computer asleep.
- Dangerouse shell code detection so agent won't delete your home by accident.
- Auto review.
- Detached LSP so that language server can be shared across harnesses and editors.
- Toolcall arg name alias for each model so that different agents make toolcall in their most familiar way.
- Local web-fetch with auto proxy tuning.
- Super-Agent skill even for external agent harness so that you can remote controll gongga harness via free remote services provided by other agent harness.

### Quality of Life

- Message/notice/interruption will wake the waiting agent immediately, turn the waited process into background.
- Provider quota update in realtime.
- Reasoning abstraction show both first line and second line so you know the reaction of the agents, and what it gonna do.
- Vscode terminal compatible.
- Worktree management: session auto create its own worktree bound to its lifetime, display worktree merged/dirty in session UI.
- Stable message UI so streaming won't interrupt your inspection of history.
- Seperate streaming widget so you can inspect history and streaming at the same time.
- Distinguish the session status between "running" and "waiting" in dispaly so you can find out which session got stuck in toolcall easily.
- Conversation outline with key item marker.
- Auto archive inactive session with session marker to exclude sessions in auto archive.

## Environment requirement

- uv (python package manager)
- git
- Github access

## Install

### Cargo (package manager)

Tui:
```sh
cargo install --git https://github.com/windwhiterain/gongga.git gongga-bundle
gongga tui
```

Desktop:
```sh
cargo install --git https://github.com/windwhiterain/gongga.git gongga-bundle --features desktop
gongga desktop
```
> warning: desktop is experimental and not actively maintained due to no maintainer use it right now.

### LocalBuild
```sh
cargo install --path crates/bundle --force
gongga tui
```

## Use
type this command in the tui to create your first session:
```tui
/new_session{"id":"hello_world", "config":{"model_config":{"model":{"model":"minicpm5-2B","provider":"gongga-official"}}}}
```
