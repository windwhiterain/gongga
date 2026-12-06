# `crates/server/src/tools/account.rs`, `crates/relay/src/relay.rs`, `crates/server/src/config.rs`

## The account a channel's program runs as

A session's `exec` is the only way an agent makes a process. Until this door existed,
that process was this server's child and therefore this *user's* process: everything a
shell could do, the agent could do, including deleting the home it was pointed at.

`[exec]` names the account a session's **default** mode (`no-del-home`) runs its programs
as; `[exec.read]` names the `read` account. `all` names no table: it is this server, so a
program under it is this user's own process, with every right that implies:

```toml
[exec]
user = "gongga-agent"                 # no-del-home: read and write, never delete
password_file = "exec/password"       # relative to the home

[exec.read]
user = "gongga-agent-ro"              # reads; a channel's own directory is its one write
password_file = "exec/password-ro"
```

Absent, nothing changes for `no-del-home`. Present, the server starts the **relay** as
that account, the relay starts the program as itself with the streams, environment and
directory it was given, and what that program starts inherits the account — the account
is the relay's own identity, not a second logon per channel. A `read` channel whose table
the home does not state is refused: it promised a jail and has no account to hold it.
`all` does not use this machinery; it starts the relay as this server, which is what every
channel did before the accounts existed. The account is read from the config when the
channel starts, and the mode from the session's row, so a mode changed mid-turn lands on
the next channel, not the running one. The relay's environment is the server's
environment with `USERPROFILE`, `HOME`, `HOMEDRIVE`, `HOMEPATH`, `USERNAME` and
`USERDOMAIN` replaced by the account's own identity. `HOME` matters beyond
Windows programs: Git Bash and MSYS tools use it to find `.ssh`, and leaving
the server's value there makes an account read the server's config and private
key even though its token is the restricted account.

## What is the boundary, and what is not

The harness enforces no policy of its own here. Which files the account may read, write
and delete is its ACLs, which is the point: the rule is on the directory, so `icacls`
states it, `icacls` changes it, and nothing has to be re-taught to a program.

This machine's rule is "read and write, never delete" over `~`, with three exceptions
that must be able to clean up after themselves — `~\.cargo`, `~\AppData\Local\Temp`,
`~\AppData\Local\mbx`. The home itself sits inside the grant since 2026-12-04, when the
user withdrew the read-only corner: the account can edit the config that names it,
which "cannot delete ≠ cannot destroy" already allowed — the one file kept outside the
grant is the password file, whose DACL names no account at all.

Two consequences worth knowing before reasoning about it:

- **Not deleting is not the same as not destroying.** A write permission can truncate or
  overwrite; the ACL stops a directory from disappearing, not a file from being emptied.
- **A rename is a delete of the old name.** So an atomic save (write beside, rename over)
  fails in `~`; an in-place overwrite works. The relay's `status` is written in place for
  exactly that reason: a torn read parses as no JSON at all, and the server's reader
  looks again.

## How it is wired

| where | what |
| --- | --- |
| `config.rs` | `[exec]` becomes `Config::exec` and names `no-del-home`; `[exec.read]` names `read`; `all` names no table and runs as this server. `[exec.setup]` says whether a pending account may be made. The tables are read at each launch (`Current::now`), so naming an account for a mode is the next channel's, not a restart's; without `create`, a table that names a user and no readable password is a startup error, and an edit that does it live keeps the last good read |
| `explore.rs` | `Mode` is the word a row keeps, and `looser_than` is the one ladder a session may not climb |
| `tools/channel.rs` | `launch_relay` reads the session's mode, picks the account the config names now, and never puts the account on the relay's own environment; `start_here` makes a pending account through `exec-setup` before the channel directory exists; `grant_channel_dir` gives a `read` channel's directory to that account before the relay writes `status` |
| `tools/account.rs` | reads the password, resolves the account's SID and `ProfileImagePath`, logs the relay on through seclogon, and hands it the log, a NUL stdin and an environment block whose profile variables name that account |
| `tools/job.rs` | `arm_handle` joins the account's relay to this server's life by the handle the logon handed back — an account's process cannot be opened by pid from this user |
| `relay/src/relay.rs` | starts the program as itself, a plain `std::process::Command`, and writes `status` in place |

The password never travels in `Words`: the `cmd` file beside a channel is readable by
anyone who can list `<home>/channels`, and a channel's description is no place for a
credential. It is read once per launch, by the server, and handed to seclogon alone; the
relay's environment and every program's carry no trace of it.

## An account the home has not made yet

A home may name an account before it exists. `[exec.setup]` is the permission:

```toml
[exec.setup]
create = true     # only then is a missing account or password "pending"
ssh = "copy"      # the shipped default; "none" opts out
```

With `create = true`, a table that names a user whose password file is missing, empty or
unreadable — or whose local user no longer exists, or whose stamp
`<home>/exec/setup-<mode>.json` is missing — is **pending**, not a startup error. Without
it, every missing password file is the startup error it already was. The account name is
still hardcoded in the table; the setup never invents one. The `password_file` key is
still required, because it is where the setup writes; only the file it names may be
absent. The shipped content's `config.toml` carries `create = true, ssh = "copy"`, so a
home that adds `[exec]`/`[exec.read]` gets a made account and a key copy by default; a
home opts out with `create = false` or `ssh = "none"`. The code's own default for an
absent table is `create = false, ssh = none`. `copy` makes the account its own copy of
`~/.ssh/id_ed25519`: the copy is owned by the account (so OpenSSH accepts it), its DACL
is that account plus `SYSTEM`/`Administrators`, and a marked `Match User` block in
`C:\ProgramData\ssh\ssh_config` points the account's `ssh` at it with `IdentitiesOnly
yes`. The account also gets its own `~/.ssh/config` and `~/.ssh/known_hosts`:
the operator's host aliases, remote users, proxy jumps and host keys are copied
in marked blocks, references to the source identity are rewritten to the copy,
and the files are owned by the account with inheritance off. The marked blocks
are replaced on re-run and removed on `remove`, leaving settings the account
added outside them. The copy's DACL is written before inheritance is dropped: `/setowner` makes the
account the owner, and once `/inheritance:r` has removed the directory's ACEs the
elevated process is neither the owner nor named, so it has no `WRITE_DAC` left to add
the account's own ACE with. Done the other way round the copy ends up with an empty
DACL that not even the administrator's filtered token can read. The source key and its DACL are not touched, and the public key is the same. A
machine with no `~/.ssh/id_ed25519` still gets its account: the copy is skipped and the
stamp records `ssh_key: false`; a later `setup` after a key is added makes it. This is a
delegation: the account can read and copy its key out — a hardlink or symlink cannot
work, because one file has one owner and one DACL and OpenSSH refuses a key another
account can read. An agent/signing service is the alternative that lets the account sign
without holding the key.

When a local channel starts, `Channels::start_here` re-reads the mode's account. If it is
pending, the server runs the content's `exec-setup` skill:

```
<runner> <home>/ship/skills/exec-setup/__main__.py --mode <mode> --home <home>
```

The runner is `[scripts]`'s interpreter and its leading arguments (the shipped uv project,
or an explicit program), else a detected Python. The server starts it with
`CREATE_NO_WINDOW`: the server is windowless, and a console child would put a window on
the operator's desktop for every try. The skill reads
`<home>/ship/config/config.toml` with `tomllib`, resolves `[exec]` or `[exec.read]`, and
starts `setup.ps1` with the user, password path, home, mode and SSH policy. `setup.ps1`
re-launches itself elevated with UAC when it is not already, through `ShellExecuteEx`
(verb `runas`, `SEE_MASK_NOCLOSEPROCESS`) and waits on the child's handle; the child is
started with `-WindowStyle Hidden` and hides its own console as its first act, so the
consent prompt is the only window this shows and there is nothing for the operator to
close. A visible console is not cosmetic: closing it is a `CTRL_CLOSE` and ends the
setup with `STATUS_CONTROL_C_EXIT` half done. The server waits. It creates the user if
missing, generates a random password (or resets one whose file is gone), writes the
password file, grants the mode's ACLs, writes the stamp, and is idempotent. `-Check`
reports without changing; `-Remove` reverses the work.

The rights the skill writes are the ones this document states below: `~` receives
`(OI)(CI)(RX,W)` for `no-del-home` or `(OI)(CI)(RX)` for `read`, `<home>` receives
`(OI)(CI)(RX)`, and `.ssh` receives `(OI)(CI)(R)` on its directory alone. The profile
grant skips `.ssh` and reparse points, so the source private key is not touched; with
`ssh = "copy"` the account gets its own copy and config block, as above. The password
file is last: inheritance off, the invoking user, `SYSTEM` and `Administrators` alone.

An inheritable ACE on `~` makes Windows rewrite every existing child's DACL in the same
call. Measured 2026-12-04 on this machine, one new account cost 201 s, of which
`C:\Users\17124` was 115 s and `AppData` 56 s. Two things keep that off the common path:

- **A grant already present is not repeated.** `Test-Grant` reads the object's ACL and
  skips `icacls` when the account already holds exactly the rights the mode asks for,
  inheritance and propagation included. So the account's own re-runs cost seconds, and
  the `ERROR_DIRECTORY` retry above does not pay again.
- **Other applications' data is a hole; their configuration is not.** Before the
  profile grant, `setup.ps1` turns inheritance off (`icacls /inheritance:d`, which
  copies the inherited ACEs as explicit, so the operator's own access is unchanged) on
  the directories a channel never opens and that hold no settings or credentials:
  `xwechat_files`, `AppData\LocalLow`, `AppData\Local\Tencent`, `AppData\Local\Steam`,
  `AppData\Roaming\Tencent|QQ|QQEX|qq_guild|NVIDIA|Image-Line|Thrive`,
  `AppData\Local\NVIDIA Corporation`, `.thumbnails` — chat history, game data, logs,
  caches. Three rules bound the list: nothing that holds a directory on the server's
  `PATH` (the channel inherits that `PATH`), nothing a build tool reads (`.cargo`,
  `.rustup`, `AppData`'s pnpm/npm/uv/pdm/npm-cache/node-gyp/zig/pypa/`mbx`/Temp), and
  nothing that is an application's settings or credentials — `Roaming\Code`,
  `Local\Zed`, `.trae-cn`, `.workbuddy`, `Roaming\TRAE SOLO`, `Roaming\mimocode` and the
  rest stay out, because a channel may run those programs and they must find their
  config. A hole is skipped at runtime when a `PATH` entry sits under it, so a machine
  that puts a bin there keeps the directory. Measured with this list: a new account's
  first setup is 89 s (201 s with no holes); the live accounts' re-runs 0.9–8 s. The
  grant does not enter a protected subtree, and the directory loop does not hand one
  back. The holes are a machine-level fact, not account state: `-Remove` leaves them,
  and any later account inherits the same exclusions.

The server allows one setup per mode at a time, so two channels that meet the same
pending account wait on one prompt. A setup that is declined or fails is the channel's
failure — it never falls back to this server's identity, for `read` or for a
`create = true` `no-del-home`. After the setup returns, the config is re-read; a password
file or stamp still missing is the same refusal, in the same words. A relay launch that
fails with `ERROR_DIRECTORY` (267) or `ERROR_ACCESS_DENIED` (5) — the account cannot enter
the home it was given — runs the idempotent setup once more and retries the relay once.
Any other launch failure is reported as it always was. A setup whose skill is not in the
home's content, or whose runner is missing, is also a refusal; a channel never runs with
more rights than the home stated.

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

On a machine that is not Windows there is no logon to ask for: `[exec]` is refused by
name, with the same never-as-this-server rule behind it.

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

Measured on this machine (2026-12-03, revised by the user 2026-12-04):

```powershell
icacls 'C:\Users\17124' /grant:r 'gongga-agent:(OI)(CI)(RX,W)' /C
icacls '<home>' /grant:r 'gongga-agent:(OI)(CI)(RX,W)' /C   # propagated over the tree with /T
icacls '<home>/exec/password' /remove:g gongga-agent        # the one file taken back out
```

`W` (Write) does not include `DELETE` or `DELETE_CHILD`, so the tree is writable and not
deletable, with no deny ACE anywhere: a later exception adds an Allow. The home's own
directory once carried `RX` instead of `~`'s `W`, so a channel could not edit the config
that named it; the 2026-12-04 revision dropped that corner and left the whole home tree
writable — the account can now edit `config.toml`, which the user stated is accepted —
and the password file keeps a DACL of `17124`, `SYSTEM` and `Administrators` alone, so
the account the file logs on cannot read how.

The two account modes are two accounts, and each one's ACL is the mode: `gongga-agent`
above for `no-del-home`; and `gongga-agent-ro` with `RX` and the one `(OI)(CI)(RX,W)`
grant its own channel's directory takes at launch for `read`. `all` is not an account: it
is `17124`, this server, and holds the user's own rights with no ACL to state. The home
directory `<home>` carries its own DACL and does not inherit from `~`, so both accounts
are granted there too -- `RX` -- or a channel start fails before it begins: the logon's
working directory is `<home>/channels`, and an account that cannot reach it is answered
with `ERROR_DIRECTORY` (267), measured on the live home 2026-12-04. Both accounts keep
`.ssh`'s own DACL: its inheritance is off, and each holds the same `(OI)(CI)(R)` the
default account had, so the directory and source `config` are readable while the
source private key -- its own DACL, `17124:(R)` alone -- stays that. The copied
private key, config and known_hosts in each account's own profile are separate
files owned by that account. `all` is `17124`, so it is the one mode that can read
the source key; that is the escape hatch, not an accident.

One directory is deliberately protected rather than opened: `~/.ssh` keeps a DACL of its
own (`/inheritance:r`, then `17124`/`SYSTEM`/`Administrators`, plus the accounts' `R`).
OpenSSH refuses a `config` or a private key that another account can read — `Bad owner or
permissions` — and that refusal is not the agent's alone: it stops this server's own
runner connections to every peer. Measured 2026-12-03: after the `~` grant propagated into
`.ssh`, `ssh whiting-remote` failed for `17124`; protecting `.ssh` restored it. Because
`.ssh` has inheritance disabled, a later re-grant on `~` does not reach it again.

## The road not taken: a logon per channel

The first shape this door had kept the relay as this server and made *it* call
`CreateProcessWithLogonW` for every program. It worked until a channel's command line
grew past the call's own limit: **1023 characters**, measured 2026-12-03/04 (payload 931
plus the call's constant 92 starts; 1024 answers `ERROR_INVALID_PARAMETER`, "参数错误"),
while plain `CreateProcessW` takes 32767. A password on the relay's environment and a
logon per channel bought nothing that the relay's own identity does not, so the logon
moved up one floor, and with it the whole question of quoting, batch files and `PATH`
resolution that a `STARTUPINFO`-driven spawn had to own. The relay's `exec.rs` module is
gone; what remains of it is the environment block builder, in `tools/account.rs`.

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
file.
