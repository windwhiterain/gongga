# `crates/relay/src/exec.rs`, `crates/relay/src/relay.rs`, `crates/server/src/config.rs`

## The account a channel's program runs as

A session's `exec` is the only way an agent makes a process. Until this door existed,
that process was this server's child and therefore this *user's* process: everything a
shell could do, the agent could do, including deleting the home it was pointed at.

`[exec]` names a local account for exactly that process:

```toml
[exec]
user = "gongga-agent"
password_file = "exec/password"   # relative to the home
```

Absent, nothing changes. Present, every channel's program is started under that account,
and every process *it* starts inherits it.

## What is the boundary, and what is not

The harness enforces no policy of its own here. Which files the account may read, write
and delete is its ACLs, which is the point: the rule is on the directory, so `icacls`
states it, `icacls` changes it, and nothing has to be re-taught to a program.

This machine's rule is "read and write, never delete" over `~`, with three exceptions
that must be able to clean up after themselves — `~\.cargo`, `~\AppData\Local\Temp`,
`~\AppData\Local\mbx` — and the home itself is read-only to the account, so a channel
cannot edit the config that names it.

Two consequences worth knowing before reasoning about it:

- **Not deleting is not the same as not destroying.** A write permission can truncate or
  overwrite; the ACL stops a directory from disappearing, not a file from being emptied.
- **A rename is a delete of the old name.** So an atomic save (write beside, rename over)
  fails in `~`; an in-place overwrite works.

## How it is wired

| where | what |
| --- | --- |
| `config.rs` | `[exec]` becomes `Config::exec`; a table that names a user and no readable password is a startup error, not a quieter home |
| `tools/channel.rs` | `launch_relay` puts `GONGGA_EXEC_USER` and `GONGGA_EXEC_PASSWORD_FILE` on the relay's own environment |
| `relay/exec.rs` | reads them, logs on, starts the program |

The password never travels in `Words`: the `cmd` file beside a channel is readable by
anyone who can list `<home>/channels`, and a channel's description is no place for a
credential. The two variables are removed from the child's environment for the same
reason — a program that does not run as the account is not told its name.

## Starting the child

`CreateProcessWithLogonW` — not `CreateProcessAsUser`, which wants
`SE_ASSIGNPRIMARYTOKEN` and `SE_INCREASE_QUOTA` that an ordinary server does not hold, and
not a logon by `LogonUser` for the same reason. The logon flag is `0`: no profile is
loaded. The account is a right the program runs under, and a roaming hive per channel
would be a second home to keep in step.

Because the API takes a `STARTUPINFO` and not a `Command`, `exec.rs` owns four things
`std::process::Command` used to do:

- **the pipes**: three `CreatePipe`s, the child's ends inheritable, this process's ends
  not (`HANDLE_FLAG_INHERIT` cleared) — otherwise a program holds the writing end of its
  own stdin and the pump never sees it close;
- **the environment block**: the relay's own, with `Words::env` on top, `NAME=VALUE\0…\0\0`
  and `CREATE_UNICODE_ENVIRONMENT` — with `lpEnvironment = NULL` the child gets
  `C:\Users\Default` for `USERPROFILE`, measured;
- **the command line**: `CommandLineToArgvW`'s quoting, written out;
- **the program**: `CreateProcess` searches `PATH` but runs no batch file, so a bare name
  is resolved against the child's own `PATH`/`PATHEXT`, and a `.cmd`/`.bat` is handed to
  `%ComSpec% /c`.

`bInheritHandles = TRUE` is what carries the three pipes across. Everything else this
process holds is already non-inheritable (std files, job handles), so nothing else crosses.

A channel that cannot log on fails, with the logon's error in the relay's message, and
says which program it refused to start. It never falls back to this process's own token:
a channel running with more rights than the home stated is the one outcome this cannot
have.

## Ending the program, and the tree it started

A `kill` in `in` closes the program's stdin first (`drain`: one line, one command), and
a non-interactive bash -- what `bash --norc --noprofile` is -- reads its commands from
that stdin, so it exits on the close. The terminate that follows lands microseconds
later, and `TerminateProcess` on a process that has already ended answers
`ERROR_ACCESS_DENIED`: the words say "access denied", the reason is "already dead"
(measured 2026-12-03; the API's own remarks say the same). The relay's account child
once answered that error by dying -- `drain`'s `?` carried it out of `run` -- and a dead
relay is the one thing a channel cannot have: `status` keeps `exit: null` for ever,
every `del_channel` waits out its deadline on a program that is already gone, and nobody
is left to say what became of it. It looked like the account's fault because std's
`Child::kill` -- the plain path -- already guards exactly this, and the hand-rolled
account child did not. `exec::Child::kill` now answers the same way: a program that
already ended is not an error, and a terminate refused with access-denied is read once
more before it is an error at all.

A kill that still cannot end the program is said in `relay.log` and survived: the relay
is what the channel still has, and the loop's next look writes the program's real exit,
whichever side of the race won.

The tree is armed by the handle, not the pid. `OpenProcess` on the account's child is
denied from this user: the ACE a seclogon child grants the caller's logon session
(`S-1-5-5-…` -- terminate, read, query, synchronize) carries no `PROCESS_SET_QUOTA`, and
Git's bash rewrites its own process DACL at startup to user, administrators and system
alone, dropping even that (measured: gone within 30 ms of start, so the plain path's
`assign(pid)` never armed an account's child either -- it failed in silence). The
handle `CreateProcessWithLogonW` hands back keeps the rights it was opened with, so
`AssignProcessToJobObject` on that handle joins the child to the chair job, and
`TerminateJobObject` ends an account's member with exit 1, measured. That is the one
handle the relay holds by construction, so both paths arm the same way: the pid a
`status` names stays what a server reads, never what the relay opens.

## Where the account's rights live

Measured on this machine (2026-12-03):

```powershell
icacls 'C:\Users\17124' /grant:r 'gongga-agent:(OI)(CI)(RX,W)' /C
icacls 'C:\Users\17124\.gongga' /inheritance:r `
  /grant:r '17124:(OI)(CI)F' 'SYSTEM:(OI)(CI)F' 'Administrators:(OI)(CI)F' 'gongga-agent:(OI)(CI)RX' /C
```

`W` (Write) does not include `DELETE` or `DELETE_CHILD`, so the tree is writable and not
deletable, with no deny ACE anywhere: a later exception adds an Allow. The home's own
directory is `RX` for the account instead of inheriting `~`'s `W`, because the config
that names the account lives in it.

One directory is deliberately outside that grant: `~/.ssh` keeps a protected DACL of its
own (`/inheritance:r`, then `17124`/`SYSTEM`/`Administrators`). OpenSSH refuses a `config`
or a private key that another account can read — `Bad owner or permissions` — and that
refusal is not the agent's alone: it stops this server's own runner connections to every
peer. Measured 2026-12-03: after the `~` grant propagated into `.ssh`, `ssh whiting-remote`
failed for `17124`; protecting `.ssh` restored it. Because `.ssh` has inheritance disabled,
a later re-grant on `~` does not reach it again.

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
