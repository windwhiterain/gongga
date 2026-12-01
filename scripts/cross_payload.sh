#!/usr/bin/env bash
# Builds the payload for a peer on another platform, from this machine.
#
# SPEC, "Bundled binary": a directory of programs detect, validate and install one
# another. A peer runs Linux where this machine runs Windows, so the programs it runs
# are built here for it -- cross-compiled, because a peer in this arrangement may have
# no Rust toolchain of its own and no way to fetch one.
#
#     scripts/cross_payload.sh                # x86_64 Linux
#     scripts/cross_payload.sh --target aarch64-unknown-linux-musl
#
# What it does, in order:
#
# 1. the target is added to this toolchain (`rustup target add`), once;
# 2. zig is fetched into `.dev/tools` if it is not there, and its checksum checked --
#    it is the C toolchain (SQLite, ring) and needs nothing installed on the machine;
# 3. the three programs are built for that target with `.dev/tools` on the path;
# 4. each lands beside this build as `gongga-<name>.<os>-<arch>.exe`, which is what
#    `pick::local_payload` looks for when a peer names that platform.
#
# Requires `mbx`, like everything else here. The C and archive tools are named through
# `CC_*`/`AR_*`, and `MBX_CC=false` keeps mbx from putting its own between them and zig.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
target="x86_64-unknown-linux-musl"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

# The platform a payload is looked up by, from the cargo triple: `linux/x86_64`.
os_arch() {
  case "$1" in
    *-linux-*) os=linux ;;
    *-windows-*) os=windows ;;
    *-darwin*) os=macos ;;
    *) echo "unknown platform in $1" >&2; exit 2 ;;
  esac
  case "$1" in
    x86_64-*) arch=x86_64 ;;
    aarch64-*) arch=aarch64 ;;
    *) echo "unknown architecture in $1" >&2; exit 2 ;;
  esac
  echo "$os/$arch"
}
platform="$(os_arch "$target")"
tag="${platform//\//-}"

tools="$root/.dev/tools"
mkdir -p "$tools"

# zig: a C compiler that carries its own libc for every target. Downloaded once.
zig_version="0.17.1"
zig_archive="zig-x86_64-windows-$zig_version.zip"
zig_sum="b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e"
zig="$tools/zig-x86_64-windows-$zig_version/zig.exe"
if [[ ! -x "$zig" ]]; then
  echo "fetching zig $zig_version"
  curl -sSL --retry 3 -C - -o "$tools/$zig_archive" \
    "https://ziglang.org/download/$zig_version/$zig_archive"
  got="$(sha256sum "$tools/$zig_archive" | cut -d' ' -f1)"
  if [[ "$got" != "$zig_sum" ]]; then
    echo "zig archive does not match its published checksum: $got" >&2
    exit 1
  fi
  python -c "import zipfile,sys;zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])" \
    "$tools/$zig_archive" "$tools"
fi

# The same target, in zig's spelling: it names the vendor only where it differs.
zig_target="${target/-unknown-/-}"

# The names cargo looks a tool up by: the triple with `-` as `_`, upper-cased for
# `CARGO_TARGET_*`. Same numbers, three spellings.
underscored="${target//-/_}"
export MBX_CC=false
# The wrappers are PowerShell, which reads a Windows path, not this shell's `/c/...`.
zig_windows="$(cygpath -w "$zig" 2>/dev/null || printf %s "$zig")"
export ZIG="$zig_windows"
export ZIG_TARGET="$zig_target"
export "CC_$underscored=$root/scripts/zig_cc.cmd"
export "AR_$underscored=$root/scripts/zig_ar.cmd"
export "CARGO_TARGET_${underscored^^}_LINKER=$root/.dev/tools/ld.lld.exe"

# rust-lld answers as an ELF linker under this name, which is how `linker-flavor=ld`
# finds it. It ships with the toolchain, so it is a copy, not a download.
lld="$(rustc --print sysroot)/lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe"
if [[ -f "$lld" && ! -f "$tools/ld.lld.exe" ]]; then
  cp "$lld" "$tools/ld.lld.exe"
fi

rustup target add "$target" >/dev/null 2>&1 || true
echo "building $target"
cd "$root"
mbx build --target "$target" -p gongga-server --bins -p gongga-relay

out="$root/target/$target/debug"
for name in runner server relay; do
  cp "$out/gongga-$name" "$root/target/debug/gongga-$name.$tag.exe"
done
echo "placed beside this build: target/debug/gongga-{runner,server,relay}.$tag.exe"
echo "a peer on $platform is now served this build's programs."