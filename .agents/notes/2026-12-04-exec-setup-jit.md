# JIT setup for a mode's exec account

## What this adds

A home names the local account each mode's channels run as (`[exec]` for
`no-del-home`, `[exec.read]` for `read`). Before this change, naming an account whose
password file did not exist was a startup error, so the operator had to make the user
and the password by hand before the first channel. Now `[exec.setup] create = true`
makes such an account **pending**, and a local channel start makes it just in time.

```toml
[exec.setup]
create = true
ssh = "none"
```

## Design

- **Content owns the privileged part.** `ship/skills/exec-setup/` is a Python package:
  `__init__.py` publishes `setup`, `check`, `remove`; `__main__.py` is the entry the
  server calls. `_setup.py` reads `<home>/ship/config/config.toml` with `tomllib`,
  resolves the mode's table, and starts `setup.ps1` beside it with `-Mode`, `-User`,
  `-PasswordFile`, `-GonggaHome`, `-Ssh` (plus `-Check` / `-Remove`).
- **Windows backend.** `setup.ps1` re-launches itself with
  `Start-Process powershell -Verb RunAs -Wait` when not elevated, exits with the
  child's code, and writes a failure record beside the stamp
  (`setup-<mode>.json.error`) because an elevated child's stderr never reaches the
  parent. `-Check` never elevates.
- **What the backend does.** Creates the user if missing (`New-LocalUser`, `net user`
  fallback), generates a random password, resets a lost one, writes the password file,
  grants the mode's ACLs, writes `<home>/exec/setup-<mode>.json`, and is idempotent.
  `-Remove` reverses it. The password file is DACL'd last to the invoking user,
  `SYSTEM` and `Administrators`, inheritance off. The profile grant skips `.ssh` and
  reparse points; `.ssh` receives only its own directory `(OI)(CI)(R)`, so the private
  key is never touched.
- **Pending** means `create` is true and any of: the password file is missing, empty or
  unreadable; the stamp is missing; the local user does not exist. The check is
  `Channels::account_pending` in `tools/channel.rs`.
- **Server trigger** is `Channels::start_here`, before the channel directory exists.
  The server runs the skill through `[scripts]`'s interpreter/arguments (the shipped uv
  project or an explicit program), else a detected Python, waits, re-reads the config,
  and launches the relay. One setup per mode at a time (an in-process map of
  `tokio::sync::Mutex`), so two channels see one prompt.
- **Refusal is a failure, not a fallback.** A declined/failed setup fails the channel
  with `permission setup declined/failed: ...`; it never runs as the server for `read`
  or for a `create = true` `no-del-home`. A missing skill or runner is the same kind of
  failure.
- **One repair.** A relay launch that fails with `ERROR_DIRECTORY` (267) or
  `ERROR_ACCESS_DENIED` (5) runs the idempotent setup once more and retries the relay
  once. `tools/account.rs` now keeps the OS error as the `anyhow` source so the code is
  readable; `logon_repairable` is the one place that decides.
- **`ssh = "copy"` is not implemented.** The config parses it, and the skill refuses it
  with "not implemented yet"; the default is `none`. No SSH key is copied.
- **Local only.** Remote channels keep running as the SSH user; `start_there` is
  untouched and no account is created on a peer.
- **Non-Windows.** The package loads; `check` returns `supported: false`; `setup` and
  `remove` refuse as `unsupported`.

Decisions worth recording:

- The `password_file` key stays required even with `create = true`; only the file it
  names may be absent. The setup has nowhere to write otherwise, and a half-stated
  table is still a config to fix.
- User existence is asked with `net user` on each pending check (opt-in through
  `create = true`), because "the operator deleted the user" is exactly the case JIT is
  for and a stamp would otherwise claim readiness.
- The stamp is the readiness record. It is written after the ACLs and the password
  file, and its absence alone makes a `create = true` account pending again.

## Protocol

Content protocol goes **22 -> 23** in both `ship/ship.toml` and
`crates/server/ship.toml`. A protocol-22 build does not call `exec-setup`; the walk
back keeps it on the last 22 commit, while the build that reads 23 gets this skill.

The content is already on `origin/main` at 23 (commit `3f70cb5`), while the code branch
is not merged. Until it is, a checkout still reading 22 reports `MISMATCH` from
`scripts/ship.sh --check`; that is the cut-over, not a broken machine: a 22 server
walks back to the last 22 commit (`19491d5`). Merging this branch and rebuilding makes
the two 23s agree.

## What was tested

- `python ship/skills/exec-setup/test_exec_setup.py` — 11 tests, all pass: per-mode
  table resolution, `all` refusal, `create` requirement, unknown `ssh`, argv spelling,
  `ssh = "copy"` refusal before any subprocess, the elevated failure record, the
  non-Windows `supported: false`, a real unelevated `setup.ps1 -Check` (reports a
  missing user/password/stamp, changes nothing), and `__main__.py --check` JSON.
- `python python/schemas.py --check skills` — the generated `schema.json` matches.
- `python python/gongga_skill.py` manifest — exactly `check`, `remove`, `setup`.
- `cargo build`, `cargo fmt --check`, the Rust gates and the channel/relay selftests: see
  the gate record in the parent report.
- `gongga-server --check-config` on a throwaway home: `create = true` with a missing
  password file parses (exit 0); flipping it to `false` fails with the old
  "password_file ... is not a file" (exit 2); `ssh = "copy"` parses (exit 0); an unknown
  `ssh` value fails (exit 2).
- `scripts/relay_account_selftest.sh`: PASS, 0 failures, 0 skips.
- `scripts/channel_selftest.sh`: every check passes except "a one-shot channel reports
  its own exit". That check compares the output to `done`, and this machine's login
  shell appends the terminal reset `ESC[H ESC[2J ESC[3J` to `bash -lc 'echo done'`
  (reproduced directly, outside the harness). The extra bytes are not this change's:
  the test home has no `[exec]`, so no JIT path runs there.

## Commits

- Code (`fix/exec-setup`): `ebc804ec` server JIT + protocol 23; `f7f02072` docs and
  this note.
- Content `origin/main`: `0ba2c98` skill, test, schema and protocol 23;
  `89a7c4c` lenient profile traversal in `setup.ps1`; `3f70cb5` an empty password
  file is reset rather than kept.

## What is not tested (manual)

The elevated path is not run in development: no UAC prompt, no real user creation. The
manual scenario is also written in `ship/skills/exec-setup/SKILL.md`:

1. In a disposable home, set `[exec.setup] create = true` and name a user that does
   not exist in `[exec]` or `[exec.read]`, with a `password_file` path that does not
   exist.
2. Start a channel in that mode. A UAC prompt appears for `powershell`.
3. Click **Yes**: the channel starts; `<home>/exec/setup-<mode>.json` and the password
   file exist; `icacls <password_file>` names only the invoking user, `SYSTEM` and
   `Administrators`; `~/.ssh/id_*` gained no ACE.
4. Repeat, click **No**: the channel fails with
   `permission setup declined/failed: ...` and does not run as the server.
5. `remove` prompts the same way and leaves the SSH key alone.

## Parent merge and content reconcile (2026-12-04)

- Code: `fix/exec-setup` merged into main as `e149aa8e` (a merge, not a fast-forward: main
  had the TUI merges on top of the branch's base). The other session's WIP was stashed
  and applied with no conflicts; its files are untouched.
- Content: the main checkout's ship had a local `b30f6bf` ("all: the trajectory, not the
  transcript") on 19491d5, and the skill had been pushed on origin/main on the same base.
  Merged them as `23f0192`, then added `5fabc56` which removes `/T` from the profile and
  home grants: the first script walked the whole tree explicitly, and the last manual
  `icacls /T` on this home ran for hours. Inheritance carries the tree; the top-level
  children get one explicit inheritable ACE and descendants inherit it. Pushed to
  origin/main; the live home will fast-forward on its next fetch.
- Gates on main after the merge: `cargo build -p gongga-server -p gongga-relay` 0,
  `cargo fmt --check` 0, `relay_account_selftest.sh` PASS 40s 0/0, `skill_contract.sh`
  PASS 12, `ship.sh --check` 0 (content 23 = build 23). The branch's
  `channel_selftest.sh` red is the known console-escape tail (reproduced outside the
  harness); the branch's test-layout and per-file comments checks were 0.
- The live server still runs the 19:17 build; the new binary is in `target/debug`. The
  JIT path is not live until the next restart, and the live home already has its
  accounts, so it would not trigger there anyway.
- Still manual: the UAC scenario above. The `gongga-agent-all` account cleanup (a dead
  account from before `all` became the server user) is also still pending; it is
  unrelated to this feature.

## `ssh = "copy"` (2026-12-04, user asked whether a link is possible first)

**Can the key be linked instead of copied?** No for a filesystem link:

- A hardlink and a symlink both resolve to one file with one owner and one DACL. If the
  DACL gives the account read, OpenSSH refuses the key for the account ("accessible by
  others") and for `17124` too (measured on a copy: "removing permissions for user
  gongga-agent-ro"); if the DACL stays `17124` only, the account cannot read it. The
  owner cannot be both users.
- An NTFS block clone (`FSCTL_DUPLICATE_EXTENTS`) shares blocks but is a separate file
  with its own owner/DACL — that is a copy, not a link.
- The only "use without a copy" is an agent/signing service: the key stays in a `17124`
  process and the account asks it to sign. That is a separate feature.

**Copy, as implemented** (`ship` content `d66a7fc`):

- `setup.ps1` copies `~/.ssh/id_ed25519` to `~/.ssh/id_ed25519_<mode>`, runs
  `icacls /setowner <account>`, then `/inheritance:r` and grants the account `(R)` plus
  `SYSTEM`/`Administrators` `(F)`. The source key and its DACL are untouched; the public
  key is unchanged (GitHub needs no new key).
- A marked `Match User <account>` block is written to
  `C:\ProgramData\ssh\ssh_config` with the copy's absolute `IdentityFile` and
  `IdentitiesOnly yes`. The block is replaced as a unit on re-run and removed by
  `-Remove`; other modes' blocks coexist. `17124`'s `ssh` ignores the Match block.
- `-Remove` deletes the copy and the config block before removing the user.
- The account can read and copy its key out: `copy` is a deliberate delegation, not a
  jail. `none` is the default; `agent` remains the alternative.

**Tests:** the skill's Python suite is 12 tests OK, including a real unelevated
`setup.ps1 -Check` planning the copy and `Match User` block; the copy itself needs UAC
and is in the manual scenario (`ship/skills/exec-setup/SKILL.md`). Content protocol stays
23: the skill is the behavior, and the 23 build already passes `ssh` through.

## `copy` is the shipped default (2026-12-04, user's request)

The user wants a machine that receives the harness to get the SSH copy by default, not
opt in. Content `272e84a`:

- `ship/config/config.toml` ships `[exec.setup] create = true, ssh = "copy"`. A home that
  names `[exec]`/`[exec.read]` therefore has its account made on first use and, when
  `~/.ssh/id_ed25519` exists, the account gets its own copy and the system config block.
  `create = false` or `ssh = "none"` opts out. The code's default for an absent table is
  still `create = false, ssh = none`; the shipped config is the default.
- `_setup.py` defaults absent `ssh` to `copy`; `setup.ps1`'s `$Ssh` defaults to `copy`.
- A machine with no `~/.ssh/id_ed25519` still gets its account: `Copy-SshKey` warns and
  returns, the stamp records `ssh = "copy", ssh_key = false`, and a later `setup` after a
  key is added makes the copy.
- The skill tests are 14 OK: absent `ssh` -> `copy`, the copy plan, and the shipped
  config itself (`test_the_shipped_config_asks_for_a_copy`).
- Content protocol stays 23: the build 23 already parses `[exec.setup]` and passes `ssh`
  to the skill; this is the skill/config behavior. A 22 build ignores the table.

Live consequence: the live home's `[exec]` accounts have no `setup-*.json` stamp, so
after the home fetches `272e84a`, the next channel of each mode is pending and runs the
setup once (UAC), writing the stamp and copying the key. The 19:41 server is the 23
build, so the config watcher sees the table after the fetch. The `all` mode is the server
user and has no account.

### A cross-session slip, corrected

My first content commit `d413c9f` included the other session's uncommitted wording edit
in `ship/config/config.toml` (the "path names the machine" paragraph) because I added the
whole file. `272e84a` restores that file to `08aceb2 + the exec-setup block`, so the
shipped tree no longer carries their pending wording; their WIP was written back to the
main ship's working tree as uncommitted. The wording remains in the public history at
`d413c9f`; the current tree and the live home do not carry it. The other session's
`python/gongga_space.py` and `skills/file/*` WIP were not committed.

## Why the setup elevates, and why the blue window (2026-12-04)

The server runs as `17124`, but the TUI starts it with the ordinary **filtered** token:
when `17124` is an administrator, UAC strips the administrator SIDs (medium integrity,
deny-only). `New-LocalUser`, `icacls /setowner <another user>` (SeRestorePrivilege), and
writing `C:\ProgramData\ssh` need the unfiltered token; the `~`/home ACLs alone would not.
Hence the consent prompt. Starting the TUI "as administrator" would remove it, at the
cost of an elevated server.

Two UI bugs made every try leave a blue console:

1. The re-launch passed `($arguments -join ' ')` as **one** argument. PowerShell received
   the flags as one word, saw no `-File`, and opened an interactive console -- the blue
   window that stayed. Fixed by `-ArgumentList $arguments` (a string[]), content
   `f9245cd`; verified with a dummy script (array form ran it and exited 0).
2. Even with the right words, the first PowerShell and the elevated child each opened a
   console. `_setup.py` now starts its child with `CREATE_NO_WINDOW`, the elevated child
   with `-WindowStyle Hidden`, and the server runs the skill's interpreter with
   `CREATE_NO_WINDOW`; content `52ba6ab`, server `run_setup` (this commit). The UAC
   prompt is the only window.

The live home was still on `1dcdc38` (the joined form) when the reports came; the fetch
and TUI restart are what apply `f9245cd` + `52ba6ab` and the no-window server.

## What actually blocked retry, and the second console bug (2026-12-04, later)

The blue window was not decoration: the operator was closing it, and closing a console
is `CTRL_CLOSE`, so the elevated setup died with `STATUS_CONTROL_C_EXIT` (`0xC000013A`)
partway — usually inside `Grant-Profile`. `-WindowStyle Hidden` on
`Start-Process -Verb RunAs` did not help (the window is created before the script runs),
and `Start-Process -Wait -PassThru` from the windowless server reported `System error.`
instead of the child's exit code. Content `95ececb` replaced it with `ShellExecuteEx`
(`runas`, `SEE_MASK_NOCLOSEPROCESS`, wait on the handle); the child starts with
`-WindowStyle Hidden` and hides its own console as its first act. Confirmed by
`console: width=120 mainwindow=0`.

Two more bugs came out of running the skill against a throwaway home:

- `Copy-SshKey` did `/setowner`, then `/inheritance:r`, then `/grant:r`. After the owner
  changed to the account and the directory ACEs were dropped, the elevated process had
  no `WRITE_DAC`, so the grant failed and left a key with an empty DACL that neither
  `17124` nor `icacls` could read — the `Access is denied` in
  `~/.gongga/exec/setup-no-del-home.json.error`. Fixed by granting first, then dropping
  inheritance (`b4aaf99`).
- The profile grant re-propagated over the whole tree on every run. `Test-Grant` now
  reads the ACL and skips `icacls` when the account already holds exactly those rights
  (`93feef3`); live re-runs are 1–15 s instead of ~115 s for the root alone.

## Caches left out of the grant (2026-12-04)

Measured: one new account cost 201 s (root 115 s, AppData 56 s). The skill now turns
inheritance off on other applications' caches before the grant (`icacls /inheritance:d`
copies inherited ACEs as explicit, so the operator's own access is unchanged) and never
hands them to the account. Build inputs are not holes: `.cargo` (28k objects),
`.rustup` (40k), `AppData` pnpm/npm/uv/pdm/npm-cache/node-gyp/zig/pypa and
`Local\cargo`/`Temp`. After the holes exist, a new account's first setup measured
**55.7 s**; a live re-run 1–15 s. A machine pays the one-time conversion when it first
runs the skill. `-Remove` leaves the holes; they are a machine fact, not account state.

The property is `AreAccessRulesProtected`, not `AccessRulesProtected`: the wrong name
returns `$null` in PowerShell and made every setup reconvert every hole (83 s per run).

## The first hole list was wrong (2026-12-04)

The list was wrong twice: it holed `AppData\Local\Microsoft`, `.moon`,
`.vscode`, `.vscode-shared` and `AppData\Local\GitHubDesktop`, all of which carry
directories on the server's `PATH` (PowerShell 7, WinGet's ripgrep/fd/ffmpeg, dotnet,
moon, lldb-dap), so the account would have run `rg` into `Access is denied`; and it then
holed editor and agent **configuration** (`Roaming\Code`, `Local\Zed`, `.trae-cn`,
`.workbuddy`, `Roaming\TRAE SOLO`, `Roaming\mimocode`), which a channel may need when it
runs those programs. Both sets were restored with `/inheritance:e` (unelevated, 35 s
total for 28 directories).

The list is now only data that no program reads: chat history (`xwechat_files`,
`Roaming\Tencent|QQ|QQEX|qq_guild`), game and media data (`LocalLow`, `Local\Steam`,
`Roaming\Thrive|Image-Line|NVIDIA`, `Local\NVIDIA Corporation`), and caches
(`.thumbnails`). Rule: a hole may hold no settings, no credential, no executable, and
nothing on `PATH` — `Set-CacheHoles` also skips a hole at runtime when a `PATH` entry
sits under it. Measured with this list: a new account's first setup **89.3 s** (201 s
with no holes, 55.5 s with the too-broad list), live re-runs 0.9–8 s, `-Remove` 133 s.
Verified as both accounts: `roaming_code=yes workbuddy=yes trae=yes zed=yes` and
`tencent=no xwechat=no localLow=no`.
