# SSH config copy for exec accounts

- Session: `ssh`; content worktree: `.worktrees/ssh-config-copy`, branch
  `fix/ssh-config-copy`; harness worktree: `.worktrees/ssh-config-copy-harness`,
  branch `fix/ssh-config-copy-docs`.
- Baseline: harness `fb9a1bce`, content `d510ea0`.
- Observed: `gongga-agent` can read and authenticate with
  `id_ed25519_no-del-home` (`Exit status 0`), but `ssh -G whiting-main` resolves
  the alias as a hostname and the remote user as `gongga-agent`. Its OpenSSH
  reads `C:\Users\gongga-agent\.ssh\config`, which did not exist.
- Change: copy the operator's SSH `config` and `known_hosts` into each exec
  account's own profile under marked blocks, rewrite the source identity to the
  account's copy, and give those files account-owned inheritance-free DACLs.
  Preserve account-added lines outside the marked blocks; remove only the marked
  blocks on `remove`. Synchronize `docs/notes/server-exec.md` and
  `docs/notes/server-explore.md`.
- Verification so far: PowerShell parse PASS; isolated marked-file idempotence
  and removal PASS; generated `ssh -G whiting-main` reports `whting`,
  `192.168.1.3`, and the copied identity; real SSH with that config returned
  `exit=0`. The existing Python suite is 13/14 in this agent session:
  `test_check_can_plan_the_ssh_copy` assumes the invoking profile owns
  `~/.ssh/id_ed25519`, but this session's profile is `gongga-agent`, where that
  source key intentionally does not exist. The same check plans the copy when
  run by the operator account.
- Real elevated application exposed an ACL-order defect: a new per-account
  config inherited only the account ACE, so `/setowner` removed the
  administrator's `WRITE_DAC` before the explicit grant. `Set-SshAcl` now grants
  first, then changes the owner, then drops inheritance. The live application
  repaired both accounts and exited 0. The writing agent's default
  `ssh -G whiting-main` now reports `whting`, `192.168.1.3`, and
  `id_ed25519_no-del-home`; default `ssh whiting-main true` returned `exit=0`.
- Published content: `08387c2` (config and known_hosts copy), then `256600d`
  (ACL order); protocol 23, `ship.sh` reported `in agreement, and published`.
- Repository gates: worktree `cargo build` exit 0; `cargo fmt --check` exit 0;
  `test-layout-check` exit 0; `skill_contract.sh` exit 0; `ship.sh --check`
  exit 0. The root checkout build exited 1 because its live
  `target/debug/gongga-tui.exe` was locked (`os error 5`); the independent
  worktree target built successfully. `comments-check` exited 1 on existing
  Rust comments (132 violations, 32 files); this change touches no `.rs` file.
  The exec-setup Python suite remains 13/14 for the profile reason above.
- Remaining: final cleanup. The live home installs the new content at its next
  server start; the account SSH state is already applied.
