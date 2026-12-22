# `crates/relay/src/restricted.rs`, `crates/relay/src/relay.rs`, `crates/server/src/tools/channel.rs`

## The permission a channel's program runs under

A session's `exec` is the only way an agent makes a process. `all` leaves that process
as this server's user. `read` keeps the relay as this server's trusted process and starts
the user's program with a Windows write-restricted, Low-integrity token. No local account,
password file, setup skill or ACL propagation is involved.

The split matters: the relay must write `cmd`, `in`, `out`, `err` and `status`, while the
program must not. The server therefore starts the relay normally and passes `--read-only`;
the relay creates the restricted token for the program and its descendants. The program
has no writable channel directory. The relay is the only writer of channel state.

An older relay refuses the unknown `--read-only` flag. A token, default-DACL, integrity or
process-creation failure fails the channel; there is no unrestricted retry. On a platform
without this Windows launcher, `read` is refused rather than silently widened.

## The token

`relay/src/restricted.rs` builds one primary token per read-mode program:

- `CreateRestrictedToken(WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE)`;
- restricting SIDs: the current logon SID and Everyone;
- `TokenIntegrityLevel`: Low, `S-1-16-4096`;
- the current default DACL merged with a full-access Everyone ACE, never replaced.

The logon SID and Everyone keep early DLL initialization, CNG and PowerShell alive. Low
integrity denies writes to ordinary Medium objects even though Everyone is a restricting
SID. The merged default DACL is required for anonymous pipes and no-window process startup;
replacing it made `whoami` and PowerShell fail during the 2026-12-22 probe.

`CreateProcessAsUserW` starts the program with piped stdin, stdout and stderr, an explicit
UTF-16 environment block, and `CREATE_NO_WINDOW`. The command line uses the same quoting
rules as Windows process creation and keeps the 32767-character path. The returned process
handle joins the relay's job object, so stopping the channel still takes the tree.

## What the boundary is, and what it is not

The token intersects **write** accesses. It does not intersect reads, sockets or process
visibility:

- the program can read every file this user can read, including SSH private keys and the
  home key;
- a program that reads the home key can greet the server as any session; the jail stops
  writes as this process, not impersonation of a writing session;
- Low-integrity objects and devices such as NUL keep their own ACL behavior;
- hard links alias the underlying file object, so a writable Low-integrity object remains
  a known alias boundary;
- AppContainer package ACEs can make a file unreadable to a Low-integrity token even when
  the same user can read it through an unrestricted process.

The harness's write-shaped tool refusals and before/after workspace report remain a second
belt. They are not the permission boundary and are not removed by this change.

## Verification

`scripts/read_mode_token_probe.ps1` is the native-token probe. It uses exactly the final
restricting list, checks Low integrity, starts ordinary and no-window `cmd`, `whoami` and
PowerShell, reads a current-user-only canary, and proves writes, creates, deletes and
renames in channel directories are denied. Its observed result is committed at
`.agents/notes/2026-12-22-read-mode-token-probe.json`.

A real `gongga-relay --read-only` channel also starts native `whoami` and PowerShell and
leaves a denied workspace write absent. Bare `whoami` may resolve to Git for Windows' MSYS
binary first on this machine; the native executable is the compatibility check.

## Retired account machinery

The following are gone: `[exec.read]`, `[exec.setup]`, `ExecAccount`, the seclogon launcher,
password files and setup stamps, per-channel account ACL grants, and the `exec-setup`
skill. Harness skills are read directly from `<home>/ship/skills`, so deleting the
skill from the content checkout removes it; there is no home retirement path. Content
protocol 32 keeps the last content that still carries it for protocol-31 builds. Existing unknown `[exec]` tables are ignored by the config loader,
but no code reads them and no account is created from them.
