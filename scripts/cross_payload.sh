#!/usr/bin/env bash
# Builds the payload for a peer on another platform, from whichever machine this runs on.
#
# SPEC, "Bundled binary": a directory of programs detect, validate and install one
# another. A peer may run a platform this machine does not, and may have no Rust
# toolchain of its own -- so the programs it runs are cross-compiled here.
#
#     scripts/cross_payload.sh                      # the target for a Linux x86_64 peer
#     scripts/cross_payload.sh --target aarch64-unknown-linux-musl
#     scripts/cross_payload.sh --target x86_64-pc-windows-gnu
#
# Nothing here is written for one operating system. The host is read from `rustc -vV`,
# zig's own download index says which archive that host takes and what it hashes to, and
# the C-toolchain shims are only put on the path where a host needs them (Windows: see
# `zig_cc.ps1`). What the script produces is named the same on every host, which is what
# `pick::local_payload` reads.
#
# Requires `mbx`, like everything else here.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
target="x86_64-unknown-linux-musl"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

# What this machine runs, as the toolchain spells it.
host="$(rustc -vV | sed -n 's/^host: //p')"
host_os="$(uname -s)"
case "$host" in
  *-windows-*) host_platform="windows" ;;
  *-darwin*) host_platform="macos" ;;
  *-linux*) host_platform="linux" ;;
  *) echo "this script does not know the host $host" >&2; exit 2 ;;
esac

# The platform a peer is looked up by, from the cargo triple: `linux/x86_64`.
case "$target" in
  *-linux-*) peer_os="linux" ;;
  *-windows-*) peer_os="windows" ;;
  *-darwin*) peer_os="macos" ;;
  *) echo "unknown platform in $target" >&2; exit 2 ;;
esac
case "$target" in
  x86_64-*) peer_arch="x86_64" ;;
  aarch64-*) peer_arch="aarch64" ;;
  i686-*) peer_arch="x86" ;;
  *) echo "unknown architecture in $target" >&2; exit 2 ;;
esac
tag="$peer_os-$peer_arch"

tools="$root/.dev/tools"
mkdir -p "$tools"

zig_version="0.17.1"
index="$tools/zig-index.json"
if [[ ! -s "$index" ]]; then
  curl -sSL --retry 3 -o "$index" https://ziglang.org/download/index.json
fi

# Which archive this host takes, and what it must hash to: zig publishes both, and reading
# them beats a table that would have to be kept in step with every release.
zig_arch="$(uname -m)"
case "$zig_arch" in
  x86_64|amd64) zig_arch="x86_64" ;;
  arm64|aarch64) zig_arch="aarch64" ;;
esac
zig_platform="$zig_arch-$host_platform"
read -r zig_archive zig_sum <<<"$(python - "$index" "$zig_version" "$zig_platform" <<'PY'
import json, sys
index, version, platform = sys.argv[1], sys.argv[2], sys.argv[3]
entry = json.load(open(index)).get(version, {})
tarball = entry.get(platform, {})
url, shasum = tarball.get("tarball", ""), tarball.get("shasum", "")
# The archive's own name: the last path segment of the URL zig published.
print(url.rsplit("/", 1)[-1] if url else "", shasum or "")
PY
)"
if [[ -z "$zig_archive" ]]; then
  echo "zig $zig_version publishes no build for $zig_platform" >&2
  exit 1
fi

zig_root="$tools/zig-$zig_platform-$zig_version"
if [[ "$host_platform" == "windows" ]]; then
  zig="$zig_root/zig.exe"
else
  zig="$zig_root/zig"
fi
if [[ ! -x "$zig" ]]; then
  echo "fetching $zig_archive"
  archive="$tools/$zig_archive"
  curl -sSL --retry 3 -C - -o "$archive" "https://ziglang.org/download/$zig_version/$zig_archive"
  got="$(sha256sum "$archive" | cut -d' ' -f1)"
  if [[ -n "$zig_sum" && "$got" != "$zig_sum" ]]; then
    echo "$zig_archive does not match its published checksum: $got" >&2
    exit 1
  fi
  mkdir -p "$tools/unpack"
  case "$zig_archive" in
    *.zip)
      python -c "import zipfile,sys;zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])" \
        "$archive" "$tools/unpack" ;;
    *.tar.xz)
      tar -xJf "$archive" -C "$tools/unpack" ;;
    *) echo "unknown archive type: $zig_archive" >&2; exit 1 ;;
  esac
  # Whatever the archive called its directory, the path this script uses is the one above.
  found="$(find "$tools/unpack" -maxdepth 1 -mindepth 1 -type d | head -1)"
  rm -rf "$zig_root"
  mv "$found" "$zig_root"
  rm -rf "$tools/unpack"
fi

# The linker for the cross target: rustup's `rust-lld`, which links every flavour and adds
# no startup objects of its own -- what makes it usable beside the sysroot's `rcrt1.o`.
# rustc chooses it by flavour only on nightly, so it is copied under the name an ELF
# linker answers to and `linker-flavor=ld` is passed alongside.
lld_source="$(rustc --print sysroot)/lib/rustlib/$host/bin/rust-lld"
[[ -x "$lld_source" ]] || lld_source="$lld_source.exe"
lld="$tools/ld.lld"
[[ "$host_platform" == "windows" ]] && lld="$lld.exe"
if [[ -x "$lld_source" ]]; then
  cp -f "$lld_source" "$lld"
fi

underscored="${target//-/_}"
export MBX_CC=false

# Windows asks a compiler for an argument list, and a PowerShell script is not one; the
# `.cmd` wrappers exist for that alone. Every other host runs a shell script, and `ar` and
# a C compiler are already there -- only the target has to be said, which `zig cc -target`
# and `zig ar` take from the same variables.
if [[ "$host_platform" == "windows" ]]; then
  zig_cli="$(cygpath -w "$zig" 2>/dev/null || printf %s "$zig")"
  export ZIG="$zig_cli" ZIG_TARGET="${target/-unknown-/-}"
  export "CC_$underscored=$root/scripts/zig_cc.cmd"
  export "AR_$underscored=$root/scripts/zig_ar.cmd"
  export "CARGO_TARGET_${underscored^^}_LINKER=$lld"
else
  # A symlink named `cc` that forwards to zig, so cc-rs finds one on the target's own
  # variable and needs no wrapper of its own.
  mkdir -p "$tools/bin"
  cc_link="$tools/bin/${zig_arch}-$peer_os-gcc"
  cat >"$cc_link" <<SH
#!/bin/sh
exec "$zig" cc -target ${target/-unknown-/-} "\$@"
SH
  chmod +x "$cc_link"
  ar_link="$tools/bin/${zig_arch}-$peer_os-ar"
  cat >"$ar_link" <<SH
#!/bin/sh
exec "$zig" ar "\$@"
SH
  chmod +x "$ar_link"
  export "CC_$underscored=$cc_link"
  export "AR_$underscored=$ar_link"
  export "CARGO_TARGET_${underscored^^}_LINKER=$lld"
fi

rustup target add "$target" >/dev/null 2>&1 || true
echo "building $target on $host"
cd "$root"
# No `--target` config in the repository: the linker is named here, for this invocation,
# so a clone that never cross-builds is unaffected.
# The runner and the relay a channel starts: a peer runs no server of its own, so
# one is not built for it.
mbx build --target "$target" -p gongga-server --bin gongga-runner -p gongga-relay

out="$root/target/$target/debug"
suffix=""
[[ "$host_platform" == "windows" ]] && suffix=".exe"
for name in runner relay; do
  cp "$out/gongga-$name" "$root/target/debug/gongga-$name.$tag$suffix"
done
echo "placed beside this build: target/debug/gongga-{runner,relay}.$tag$suffix"
echo "a peer on $peer_os/$peer_arch is now served this build's programs."