# The bundle carries the other desktop's runner and relay

2026-12-05. User's request: one cross-platform build script that builds this
platform's non-bundle bins and the remote bins, and `cargo build` of the bundle
calls it and embeds both.

## What was there

`crates/bundle/build.rs` ran a nested `cargo build -p gongga-server -p gongga-tui
-p gongga-client -p gongga-relay` and embedded the five local programs. A bundle
installed on this machine therefore carried no `gongga-runner.linux-x86_64`, and
`remote::pick::local_payload` refused a Linux peer: the pair it reads beside the
server was not there.

`scripts/cross_payload.sh` already knew how to build one peer's pair, but nothing
called it from the bundle build, and its knowledge (zig archive and checksum,
`rustup target add`, the C-toolchain wrappers, `rust-lld`, `MBX_CC=false`) was in
that shell only.

## What is new

| where | what |
| --- | --- |
| `scripts/payload.sh` | The one implementation: builds the local five and, for each target, the remote runner and relay, copies them to `--out/<profile>/`, writes `name<TAB>path` to `--manifest` |
| `scripts/cross_payload.sh` | A wrapper: `--target` becomes `--targets`, output stays `target/debug` or `target/release` beside the build |
| `crates/bundle/build.rs` | Runs the script with `--cargo`, `--out`, `--manifest`, `--target-dir`; embeds every manifest line from `OUT_DIR` |

The local set is the five the bundle already carried: `gongga-server`,
`gongga-runner`, `gongga-relay`, `gongga-client`, `gongga-tui`. The remote set is
`gongga-runner` and `gongga-relay` for each target: a peer runs no server.

Default target, per the user's rule:

| host | target |
| --- | --- |
| Windows | `x86_64-unknown-linux-musl` |
| Linux | `x86_64-pc-windows-gnu` |
| macOS | both |

`--targets` takes a list. A target the script cannot link (macOS) is refused with
a reason. The bundle build fails, with the script's output, if `bash`, `zig`, the
target std, or the network is missing: an embedded pair that silently vanished
would only fail later, on the peer.

## Names

A cross target's cargo output carries **the target's** suffix
(`gongga-runner.exe` for `x86_64-pc-windows-gnu`, none for Linux). The placed
name carries **the host's** suffix, because `remote::pick` reads the file beside
the server with `std::env::consts::EXE_SUFFIX`:

    gongga-runner.linux-x86_64.exe      (built on Windows)
    gongga-runner.windows-x86_64        (built on Linux)

The manifest name has no suffix; `payload::file_name` adds the host's suffix when
the bundle places it. That is the same rule the local five already followed.

## Evidence (2026-12-05, worktree `.worktrees/bundle-payload`)

- `bash scripts/payload.sh` → 7 programs in `target/payload/debug`, manifest names
  the five plus `gongga-runner.linux-x86_64` and `gongga-relay.linux-x86_64`.
- `mbx build -p gongga-bundle` → exit 0; `bash scripts/bundle.sh` → exit 0,
  `.dev/dist/gongga` 222 MB, `--version` twice in a scratch home.
- The bundle run with `GONGGA_HOME=.dev/bundle-probe ./target/debug/gongga.exe
  --version` placed 7 files in `<home>/payload/<stamp>/`.
- First four bytes: `gongga-server.exe` and `gongga-runner.exe` are `4D 5A 78 00`;
  `gongga-runner.linux-x86_64.exe` and `gongga-relay.linux-x86_64.exe` are
  `7F 45 4C 46` — the cross pair is ELF, not a renamed Windows binary.
- `bash scripts/cross_payload.sh` → exit 0, the pair in `target/debug`, unchanged
  command and output.
- `mbx build` 0, `mbx fmt --check` 0, `test-layout-check` 0 violations,
  `skill_contract.sh` PASS, `comments-check` 124 (same as `main`; one new section
  was shortened until the count matched).

## Not tested

- A Linux host building `x86_64-pc-windows-gnu`: the linker there is `zig cc`,
  not `rust-lld`, because `ld.lld` is the ELF driver. The branch exists and the
  wrapper is the one cc-rs already uses; no Linux host was run.
- A macOS host (defaults to both targets).
- `--profile release` through the bundle: the script accepts it and maps the
  directory to `release`, and `build.rs` passes the parent's profile; only the dev
  path was built end to end.
