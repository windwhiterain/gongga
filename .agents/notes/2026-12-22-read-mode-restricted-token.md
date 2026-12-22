# 2026-12-22 — read mode without a Windows account

## Status

Probe complete; product implementation not started. The user approved investigating a
restricted-token replacement and explicitly accepted the widened read boundary (the
current user's readable files, including SSH private keys and the home key). The
architecture below changes the old "channel directory is writable" contract and needs
approval before implementation.

## Why the first shape was rejected

`docs/notes/server-exec.md` records an older restricted-token probe that failed process
initialization. A new native probe on Windows 11 build 26200 reproduced the failure when
the token's default DACL was replaced or granted only to a capability SID:

- `cmd.exe` could run, but `whoami.exe` and PowerShell failed.
- `CREATE_NO_WINDOW` returned `0xC0000142`.
- A capability-only token without Everyone also failed `whoami` and PowerShell.

Setting a Low mandatory label on a channel directory with `SetNamedSecurityInfoW` failed
with `Access is denied` in the current non-elevated server token. Therefore the proposed
"restricted relay plus per-channel writable Low directory" would require elevation and a
standing Low label. It is not the no-account, no-setup shape requested.

## Working shape

Keep the relay as this server's trusted process. It owns `cmd`, `in`, `out`, `status`, and
the child's pipes as it does today. A read-mode channel starts its user program with a
restricted primary token created by the relay:

- `CreateRestrictedToken(WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE)`.
- Restricting SIDs: the current logon SID and Everyone.
- Token integrity: Low (`S-1-16-4096`).
- Merge a full-access Everyone ACE into the token's existing default DACL. Do not replace
  the DACL: the merged form is required for PowerShell and no-window startup.
- Start with `CreateProcessAsUserW`, preserving the relay's 32767-character command-line
  path. Any token, DACL, integrity, or process-creation failure fails the channel; never
  spawn unrestricted.

The user program has no writable channel directory. The relay remains the only writer of
channel state, so no per-channel capability SID, directory relabeling, account, password,
or UAC setup is needed.

## Observed results

Probe: `.dev/read-token-probe.ps1` in worktree `mode-read-token`.
Latest result: `.dev/read-token-probe/run-7c4e9d92e1f349a2bbe93fb144d5df2f/result.json`.

| scenario | observed |
| --- | --- |
| ordinary `cmd.exe` | exit 0 |
| `CREATE_NO_WINDOW` `cmd.exe` | exit 0 |
| `whoami.exe` | exit 0, current user |
| PowerShell `Write-Output` | exit 0 |
| read workspace file | exit 0 |
| read current-user-only canary | exit 0 |
| write workspace | exit 1, `Access is denied.` |
| write channel directory | exit 1, `Access is denied.` |
| write second channel directory | exit 1, `Access is denied.` |

The earlier `powershell-identity` scenario exits 1 because its `findstr` text does not
match `whoami /groups`; the separate PowerShell `Write-Output` scenario is the startup
check and exits 0.

## Boundaries to document and approve

- Reads are the current user's reads, including SSH private keys and the home key.
- Writes are denied, but reads, sockets, and process visibility are not confined.
- Low-integrity objects and devices such as NUL retain their own ACL behavior.
- The relay is trusted code; the restriction applies to the user program and descendants.
- This replaces the old contract that a read channel could write its own directory.

## Implementation scope after approval

1. Rewrite SPEC's Exec Account section and synchronize `docs/notes/server-exec.md`,
   `server-channel.md`, `server-explore.md`, `server-config.md`, `server-commands.md`, and
   mode descriptions.
2. Remove `[exec.read]`, `[exec.setup]`, account setup state, password paths, and the
   `exec-setup` skill and its on-disk artifacts.
3. Add a relay-side Windows restricted-token launcher; keep Unix behavior unchanged.
4. Replace `scripts/relay_account_selftest.sh` with a no-account real-process self-test
   covering read, denied writes, PowerShell, no-window startup, and fail-closed behavior.
5. Run the required build, format, comments, layout, skill-contract, handoff, and ship
   gates that apply, recording exit codes and a verification JSON.
