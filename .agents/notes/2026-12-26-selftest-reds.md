# The two stale self tests: content and channel notice

Date: 2026-12-26
Branch: `fix/selftest-reds`
Worktree: `C:/resource/gongga/.worktrees/selftest-reds`

Both were red on `main` before this branch, each against an API that moved under it.

## content_selftest.sh

- Its fixture `ship.toml` had no `ptc` field, which the server now requires, so the
  home refused to start.
- It copied the runtime from `ship/python/`, which the content no longer ships: the
  runtime lives in `ship/skills/gongga` and the PTC project in `ship/skills/ptc`, and
  the manifest names them. The fixture now copies both packages and declares
  `python = "skills/gongga"` and `ptc = "skills/ptc"`.
- `ask` passed the UDP port as `--server`, which the CLI reads as `GONGGA_HTTP`; it
  now takes `--server` from `$home/server.http` and the key from `server.key`, and
  `start` waits for `server.http`.
- `new_session` requires `config`: the fixture asks with `"config":{}`.
- The broken-config scenario expected the next call to re-read the config and the log
  to say "did not parse". The config is read once and re-read only by `update_config`,
  whose refusal names the file; the check asks that command and looks for `ok:false`
  and the file name.
- The tidy (removing an older build's copies) runs in the background update, so the
  removals are awaited rather than assumed done when the socket is up.

`PASS · content · ded67803`.

## channel_notice_selftest.sh

- The CLI endpoint, per restart (`server.http`), instead of the UDP port.
- `set_session` takes `config.model_config.model` and `config.workspace.cwd`.
- The fake roster model now states a `price`.
- "not woken by a queued notice" was measured by the transcript index, which moves
  now that the restart delivers the queued notice as a row without starting a turn.
  It is measured by `turn start session=quiet` in that run's log instead.
- `data_field` read the whole trajectory as an argv argument and hit Windows'
  `Argument list too long`; it reads its text from stdin now.

`PASS · 87s · ded67803`.

## Also

`gongga-agents` was recorded on `main` at a commit that only ever existed in a deleted
worktree, so `git submodule update --init` could not fetch it. The gitlink now names
the published `47ea784`.
