# A verification script deleted part of the profile (2026-12-04)

## What happened

While checking that `gongga-server --check-config` accepted a new `[session]` key,
a throwaway script began with:

```powershell
$home = 'C:\Users\17124\AppData\Local\Temp\gongga-check'
```

`$HOME` is a PowerShell automatic variable and is read-only. The assignment fails
with "Cannot overwrite variable HOME because it is read-only or constant", the
script keeps running (the default `$ErrorActionPreference` is `Continue`), and
`$home` is still `C:\Users\17124`. The script then created `/ship/config` and
`/server.key` **in the profile root** and ended with
`Remove-Item -LiteralPath $home -Recurse -Force -ErrorAction SilentlyContinue`,
which began deleting the whole profile. The OpenCode server restarted mid-call and
killed the shell, so the delete stopped part way.

## What was lost

- `~/.agents/`: `keys.toml`, `skills/` links, and the `local` branch of
  `gongga-agents` (never pushed; the remote has only main/backup/feature branches)
- `~/.ssh/`: `config`, `config.bak`, `known_hosts*`, `hosts.new`
- `~/.gongga/`: `ship/`, `exec/` (passwords + stamps), `server.key`, `bin/`,
  `server.log`
- `.cargo/`, `.rustup/`, `.vscode/`, `.workbuddy/`, `.workbuddy-key-fallback/`,
  `.trae-cn/`, `.codebuddy/`, `.model_pool/`, `.moon/`, `.gemini/`, `.tmeet/`,
  `.stepcode/`, `.steppage-mcp/`, `.sheetagent/`, `.thumbnails/`,
  `.ai_completion/`, `.icube-remote-ssh/`

Survived: `AppData/` (Temp, mbx, pnpm, npm, WinGet, VS Code data), Desktop,
Documents, Downloads, OneDrive, the three SSH private keys, `~/.gongga/gongga.db`
(1.3 GB), `~/.gongga-client/`, and the whole `C:\resource\gongga` checkout.

## How it was put back

- `keys.toml`: rebuilt from the 14 `*_API_KEY` environment variables through
  `providers.toml`'s own `id`/`key_env` map (the keystore maps route id to key).
- `~/.agents/gongga-agents`: merged from `C:\resource\gongga\gongga-agents` (the
  other clone; its working tree carries the live roster). Note: that clone's `.git`
  is a worktree pointer, so the copy shares the dev repository's gitdir.
- `~/.agents/skills`: junctions to each skill in that clone (14).
- `~/.ssh/config`: rewritten verbatim from a verification transcript that had
  printed it earlier; `Host github.com` + `accept-new` added, `known_hosts`
  re-seeded on the first `git ls-remote`.
- `~/.gongga/ship`: cloned from `C:/resource/gongga/ship`, `local` branch carries
  `[ship] url` and `[exec]`/`[exec.read]`. Content states `mode = "no-del-home"`,
  so this home needs no `[session]` override.
- `~/.gongga/exec`: `__main__.py --mode no-del-home` and `--mode read` rerun; the
  accounts still existed, so the passwords were reset and the stamps rewritten.
- `.cargo`/`.rustup`: reinstalled with `rustup-init -y --profile default
  --default-toolchain stable` through the machine's proxy.

Not recoverable locally: VS Code extensions/state and the other per-application
data above; the applications rebuild most of it, logins have to be redone. There
were no shadow copies or restore points on the volume, and `Remove-Item` does not
use the Recycle Bin.

## Rules this incident earns

- Never name a PowerShell variable `$home`, `$profile`, `$pwd`, `$pid`, `$input`,
  `$args`, `$error`, `$env:...`-adjacent or any other automatic variable. Use
  `$gongga_home`, `$check_home`, `$target`.
- Set `$ErrorActionPreference = 'Stop'` in any throwaway script that writes or
  deletes.
- Before `Remove-Item -Recurse`, assert the path: non-empty, rooted, under a named
  root, and not equal to a home/profile. Print it and remove only after the assert.
- A script that deletes a temp directory must build that path from a constant, not
  from a variable it may have failed to assign.
