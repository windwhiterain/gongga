# `crates/server/src/tools/account.rs`, `crates/relay/src/relay.rs`, `crates/server/src/config.rs`

## The account a channel's program runs as

A session's `exec` is the only way an agent makes a process. Left alone that process is
this server's child and therefore this *user's* process: everything a shell could do, the
agent could do, including deleting the home it was pointed at.

The home states one account, and it is the jail's: `[exec.read]` names the account a
`read` session's programs run as. `all` — the default — names no table, because it *is*
this server: a program under it is this user's own process, with every right that
implies. What keeps such a program from deleting the home is not an account but
`tools/destructive.rs`, a match on the command's words; see
`docs/notes/server-destructive.md` for why that is a guess and why the account that used
to be the wall was deleted.

```toml
[exec.read]
user = "gongga-agent-ro"              # reads; a channel's own directory is its one write
password_file = "exec/password-ro"    # relative to the home

[exec.setup]
create = true                         # a missing account is a channel's setup, not a startup error
ssh = "copy"                          # the account gets its own copy of the SSH identity
```

When the table is present the server starts the **relay** as that account, the relay
starts the program as itself with the streams, environment and directory it was given,
and what that program starts inherits the account — the account is the relay's own
identity, not a second logon per channel. A `read` channel whose table the home does not
state is refused: it promised a jail and has no account to hold it. `all` does not use
this machinery; it starts the relay as this server, which is what every channel did
before the accounts existed. The account is read from the config when the channel starts,
and the mode from the session's row, so a mode changed mid-turn lands on the next
channel, not the running one.

A home that still states `[exec] user`/`password_file` is a config error, not a quieter
home: the mode those keys made an account for was removed on 2026-12-08, so nothing would
log on as that user, and `15-to-16.py` rewrites the rows that named it.

## What is the boundary, and what is not

For the reading account the harness enforces no policy of its own: which files it may
read and write is its ACLs, which is the point — the rule is on the directory, so
`icacls` states it, `icacls` changes it, and nothing has to be re-taught to a program.
This machine's rule is `(OI)(CI)(RX)` over `~` and `(OI)(CI)(RX)` over `<home>`, so a
read channel can start a program and cannot change a file; the one write it holds is its
own channel directory, granted per channel (see `docs/notes/server-channel.md`).

The harness's own refusals are a second belt, for the one surface no account on this
machine is stopped from writing — a workspace outside `~` — and for a mode whose account
the home has not named: the write-shaped tools are refused outright, and a program that
wrote anyway is still reported.

## How it is wired

| where | what |
| --- | --- |
| `config.rs` | `[exec.read]` becomes `Config::exec.read`; `all` names no table and runs as this server. `[exec.setup]` says whether a pending account may be made. The table is read at each launch (`Current::now`), so naming an account for a mode is the next channel's, not a restart's; without `create`, a table that names a user and no readable password is a startup error, and an edit that does it live keeps the last good read |
| `explore.rs` | `Mode` is the word a row keeps (`all`, `read`), and `looser_than` is the one ladder a session may not climb |
| `tools/channel.rs` | `launch_relay` reads the session's mode, picks the account the config names now, and never puts the account on the relay's own environment; `start_here` makes a pending account through `exec-setup` before the channel directory exists; `grant_channel_dir` gives a `read` channel's directory to that account before the relay writes `status` |
| `tools/account.rs` | reads the password, logs the relay on through seclogon, and hands it the log, a NUL stdin and this server's environment block |
| `tools/job.rs` | `arm_handle` joins the account's relay to this server's life by the handle the logon handed back — an account's process cannot be opened by pid from this user |
| `relay/src/relay.rs` | starts the program as itself, a plain `std::process::Command` with no logon of its own |

## An account the home has not made yet

```toml
[exec.setup]
create = true       # a missing account or password file is pending, and only then is a setup run
ssh = "copy"        # the shipped default; "none" opts out
```

With `create = true`, a table that names a user whose password file is missing, empty or
unreadable — or whose local user no longer exists, or whose stamp
`<home>/exec/setup-read.json` is missing — is **pending**, not a startup error. Without
it, every missing password file is the startup error it already was. The account name is
still hardcoded in the table; the setup never invents one.

When a local channel starts, `Channels::start_here` re-reads the mode's account. If it is
pending, the server runs the content's `exec-setup` skill:

```
<runner> <home>/ship/skills/exec-setup/__main__.py --mode read --home <home>
```

The runner is `[scripts]`'s interpreter and its leading arguments (the shipped uv project,
or an explicit program), else a detected Python. The server starts it with
`CREATE_NO_WINDOW`: the server is windowless, and a console child would put a window on
the operator's desktop for every try. The skill reads
`<home>/ship/config/config.toml` with `tomllib`, resolves `[exec.read]`, and starts
`setup.ps1` with the user, password path, home, mode and SSH policy. `setup.ps1`
re-launches itself elevated with UAC when it is not already, through `ShellExecuteEx`
(verb `runas`, `SEE_MASK_NOCLOSEPROCESS`) and waits on the child's handle; the child is
started with `-WindowStyle Hidden` and hides its own console as its first act, so the
consent prompt is the only window this shows and there is nothing for the operator to
close. A visible console is not cosmetic: closing it is a `CTRL_CLOSE` and ends the setup
with `STATUS_CONTROL_C_EXIT` half done. The server waits. It creates the user if missing,
generates a random password (or resets one whose file is gone), writes the password file,
grants the account's ACLs, writes the stamp, and is idempotent. `-Check` reports without
changing; `-Remove` reverses the work.

The rights the skill writes are the ones this document states above: `~` receives
`(OI)(CI)(RX)`, `<home>` receives `(OI)(CI)(RX)`, and `.ssh` receives `(OI)(CI)(R)` on
its directory alone. The profile grant skips `.ssh` and reparse points, so the source
private key is not touched; with `ssh = "copy"` the account gets its own copy and config
block, as above. The password file is last: inheritance off, the invoking user, `SYSTEM`
and `Administrators` alone.

An inheritable ACE on `~` makes Windows rewrite every existing child's DACL in the same
call. Measured 2026-12-04 on this machine, one new account cost 201 s, of which
`C:\Users\17124` was 115 s and `AppData` 56 s. Two things keep that off the common path:

- **A grant already present is not repeated.** `Test-Grant` reads the object's ACL and
  skips `icacls` when the account already holds exactly the rights the mode asks for,
  inheritance and propagation included. So the account's own re-runs cost seconds, and
  the `ERROR_DIRECTORY` retry below does not pay again.
- **A hole is a subtree the account never enters.** Before the profile grant,
  `setup.ps1` turns inheritance off (`icacls /inheritance:d`, which copies the inherited
  ACEs as explicit, so the operator's own access is unchanged) on the directories nobody's
  account needs and that hold chat history, game data, logs or caches:
  `xwechat_files`, `AppData\LocalLow`, `AppData\Local\Tencent|Steam|NVIDIA Corporation`,
  `AppData\Roaming\Tencent|QQ|QQEX|qq_guild|NVIDIA|Image-Line|Thrive`, `.thumbnails`. The
  inheritable ACE is then never written into those subtrees, and a later re-grant does
  not reach them. The list is data, and two rules bound it: nothing a channel has to run
  — a hole holding a `PATH` entry is skipped at runtime — and nothing a program needs to
  find its settings, because a read channel may run those programs. Measured on
  2026-12-04 after a name-based list holed `AppData\Local\Microsoft`, `.moon`, `.vscode`
  and `GitHubDesktop`: the channel's `rg` answered `Access is denied`, hence the `PATH`
  rule. The holes are a machine-level fact, not account state: `-Remove` leaves them, and
  any later account inherits the same exclusions.

The server allows one setup at a time, so two channels that meet the same pending account
wait on one prompt. A setup that is declined or fails is the channel's failure — it never
falls back to this server's identity. After the setup returns, the config is re-read; a
password file or stamp still missing is the same refusal, in the same words. A relay
launch that fails with `ERROR_DIRECTORY` (267) or `ERROR_ACCESS_DENIED` (5) — the account
cannot enter the home it was given — runs the idempotent setup once more and retries the
relay once. Any other launch failure is reported as it always was. A setup whose skill is
not in the home's content, or whose runner is missing, is also a refusal; a channel never
runs with more rights than the home stated.

JIT is local only. A channel on a peer runs as the connecting SSH user and is not set up
here; the server never creates an account on another machine. `all` has no account to
make. The backend is Windows-only: on Linux and macOS the package still loads, `check`
answers `supported: false`, and `setup`/`remove` refuse as `unsupported`. The manual UAC
scenario — including the declined prompt — is in `ship/skills/exec-setup/SKILL.md`.

## Starting the relay

`CreateProcessWithLogonW` — not `CreateProcessAsUser`, which wants
`SE_ASSIGNPRIMARYTOKEN` and `SE_INCREASE_QUOTA` that an ordinary server does not hold, and
not a logon by `LogonUser` for the same reason. The logon flag is `0`: no profile is
loaded. The account is a right the relay runs under, and a roaming hive per channel
would be a second home to keep in step.

What the logon call is asked to start is small by construction: the relay's own words —
a program path, a directory, two numbers, ~100 characters. The call's command line is
cut at **1023 characters** — measured 2026-12-03/04: payload 931 plus the call's own
constant 92 starts, 1024 answers `ERROR_INVALID_PARAMETER`, and a `powershell -Command`
of one kilobyte fell off it, as did every pcg session's long one-liners — and a launch
this server owns can never reach that ceiling. The long command lines are the relay's
own `CreateProcessW` ones: **32767 characters**, `std::process::Command`, because the
program runs as the process that started it. That is the whole reason the logon moved
here: a relay that logged its own programs on was the shape that paid the 1023 cliff on
every channel.

Because the API takes a `STARTUPINFO` and not a `Command`, `account.rs` owns three things
`std::process::Command` used to do:

- **the handles**: the relay's log, opened by this server and handed over — the account
  writes to a handle, never to a path it would have to be granted — with a NUL stdin
  beside it, all made inheritable, or the handles the `STARTUPINFO` names do not cross;
- **the environment block**: this server's own, `NAME=VALUE\0…\0\0` and
  `CREATE_UNICODE_ENVIRONMENT` — with `lpEnvironment = NULL` the child gets
  `C:\Users\Default` for `USERPROFILE`, measured. The relay merges `Words::env` on top,
  which is the whole environment a program sees: the account's programs run against
  this server's world, not a stripped one;
- **the window**: `CREATE_NO_WINDOW`, the same flag the plain relay gets — a background
  start may not flash a console for every channel, and the relay's program inherits the
  hidden console, so a Git bash does not allocate a window of its own.

`bInheritHandles = TRUE` is what carries the handles across. Everything else this process
holds is already non-inheritable, so nothing else crosses.

A logon that fails fails the channel, with the logon's own words — `ERROR_LOGON_FAILURE`,
the account disabled, the password file unreadable — and says which account it refused
to start a relay as. It never falls back to this process's own token: a channel running
with more rights than the home stated is the one outcome this cannot have.

On a machine that is not Windows there is no logon to ask for: `[exec.read]` is refused
by name, with the same never-as-this-server rule behind it.

## Ending the program, and the tree it started

A `kill` in `in` closes the program's stdin first (`drain`: one line, one command), and
a non-interactive bash -- what `bash --norc --noprofile` is -- reads its commands from
that stdin, so it exits on the close. The terminate that follows lands microseconds
later, and `TerminateProcess` on a process that has already ended answers
`ERROR_ACCESS_DENIED`: the words say "access denied", the reason is "already dead"
(measured 2026-12-03; the API's own remarks say the same). The hand-rolled account child
this door once had answered that error by dying -- `drain`'s `?` carried it out of `run`
-- and a dead relay is the one thing a channel cannot have: `status` keeps `exit: null`
for ever, every `del_channel` waits out its deadline on a program that is already gone,
and nobody is left to say what became of it. It looked like the account's fault because
std's `Child::kill` already guards exactly this -- one look before the terminate, and a
refusal answered by an already-ended process read once more -- and the hand-rolled child
did not. The program is std's child now, on the account path as on the plain one, so the
guard is the same by construction rather than by copy.

A kill that still cannot end the program is said in `relay.log` and survived: the relay
is what the channel still has, and the loop's next look writes the program's real exit,
whichever side of the race won.

The tree is armed by handles, never by pids, on both of its floors. `OpenProcess` on the
account's process is denied from this user: the ACE a seclogon child grants the caller's
logon session (`S-1-5-5-…` -- terminate, read, query, synchronize) carries no
`PROCESS_SET_QUOTA`, and Git's bash rewrites its own process DACL at startup to user,
administrators and system alone, dropping even that (measured: gone within 30 ms of
start). The relay joins its program to the chair job by the handle `std::process::Command`
owns -- a handle carries the rights it was opened with -- and `TerminateJobObject` ends
an account's member with exit 1, measured. The server joins the account's *relay* the
same way (`tools/job.rs arm_handle`), by the handle seclogon handed back, because a pid
cannot be opened at all. The pid a `status` names stays what a server reads, never what
anything opens.

## Where the account's rights live

Measured on this machine (2026-12-03, revised by the user 2026-12-06):

| object | the reading account holds |
| --- | --- |
| `~` and every child but `.ssh`, reparse points and the holes | `(OI)(CI)(RX)` |
| `<home>` | `(OI)(CI)(RX)` — it must reach the content, the binaries and the key |
| `<home>/channels/ch-…` | `(OI)(CI)(RX,W)` — its own, granted per channel, so the relay can write `status` in place |
| `.ssh` (directory and `config`) | `(OI)(CI)(R)`, the same grant the default account had |
| `~/.ssh/id_ed25519` | nothing: its DACL is this user's alone |
| `exec/password-ro` | nothing: inheritance off, this user, `SYSTEM`, `Administrators` |

`~/.ssh` keeps a DACL of its own (`/inheritance:r`, then this user/`SYSTEM`/
`Administrators`, plus the account's `(OI)(CI)(R)`). OpenSSH refuses a `config` or a
private key that another account can read — `Bad owner or permissions` — and that
refusal is not the agent's alone: it stops this server's own runner connections to every
peer. Measured 2026-12-03: after a `~` grant propagated into `.ssh`, `ssh whiting-remote`
failed for this user; protecting `.ssh` restored it. Because `.ssh` has inheritance
disabled, a later re-grant on `~` does not reach it again.

The reading account can read `<home>/server.key`, because the `gongga_cli` route needs
it, and a program that reads the key can greet the server as any session. So the jail
stops a program writing as itself; it does not stop one that impersonates a writing
session. A per-session credential is the fix this build does not make.

## The road not taken: a logon per channel

The first shape this door had kept the relay as this server and made *it* call
`CreateProcessWithLogonW` for every program. It worked until a channel's command line
grew past the call's own limit: **1023 characters**, measured 2026-12-03/04, while plain
`CreateProcessW` takes 32767. A password on the relay's environment and a logon per
channel bought nothing that the relay's own identity does not, so the logon moved up one
floor, and with it the whole question of quoting, batch files and `PATH` resolution that
a `STARTUPINFO`-driven spawn had to own. The relay's `exec.rs` module is gone; what
remains of it is the environment block builder, in `tools/account.rs`.

## The road not taken: a restricted token

`CreateRestrictedToken` + `WRITE_RESTRICTED` + a restricting SID looks like the tidier
shape — same user, no password, one `CreateProcessAsUser` — and it does deny `DELETE`
while allowing writes. It also breaks process startup, measured with a probe that used
`CreateProcessAsUser` on a token restricted by `S-1-1-0`, `S-1-5-11` and the account's
SID:

| program | result |
| --- | --- |
| `cmd.exe /c dir` | works |
| `cmd.exe /c <a .cmd file>` | exits 1, no output |
| `whoami.exe` | `0xC0000142` (`STATUS_DLL_INIT_FAILED`) |
| `powershell.exe` | `0xC0000142` |
| with `WRITE_RESTRICTED` only | `0xC0000022` instead |

The restricting SIDs take part in every object's access check, and the objects a process
needs before `main` — `\KnownDlls`, `\BaseNamedObjects`, the window station — grant the
user and logon SIDs, not a SID invented for the sandbox. Making that work is a sandbox
library's job (Chromium's, for one). A second account is one API call and a password
file — and for the *reading* mode, which is what is left, an account is still exactly the
right tool: a jail that is read-only has no cache to commit.
