#!/usr/bin/env bash
# Build the distribution payload in one place.
#
#   scripts/build.sh                        # this platform's five programs, plus
#                                             # the pair for the other platform
#   scripts/build.sh --profile release
#   scripts/build.sh --targets x86_64-pc-windows-gnu
#   scripts/build.sh --local-only
#
# The local five are the programs `crates/bundle` carries: gongga-server,
# gongga-runner, gongga-relay, gongga-client and gongga-tui. The remote two are
# gongga-runner and gongga-relay for each target: a peer runs no server of its own
# and does not build one (docs/notes/server-remote.md).
#
# `crates/bundle/build.rs` runs this script and embeds what its manifest names,
# so the file `cargo bundle` produces carries both sets. The peer set keeps this host's
# architecture and changes only the operating system: a peer of the same architecture is
# the one a payload can be placed on, whatever desktop it runs. `--targets` takes a
# comma- or space-separated list and replaces it.
#
# The build runs in a side target directory of its own (`--target-dir`), because a
# nested cargo waiting for the target directory its parent holds deadlocks the
# build that started it. The programs are copied to `--out` under the names the
# bundle and `remote::pick` read.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
profile="dev"
out="$root/target/payload"
manifest=""
target_dir="$root/target/bundle-payload"
cargo="${CARGO:-cargo}"
targets=""
build_local=1
build_remote=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --profile) profile="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --manifest) manifest="$2"; shift 2 ;;
    --target-dir) target_dir="$2"; shift 2 ;;
    --cargo) cargo="$2"; shift 2 ;;
    --targets) targets="$2"; shift 2 ;;
    --target) targets="$2"; shift 2 ;;
    --local-only) build_remote=0; shift ;;
    --remote-only) build_local=0; shift ;;
    -h | --help) sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$profile" in
  dev) profile_dir="debug" ;;
  release) profile_dir="release" ;;
  *) echo "--profile must be dev or release, not $profile" >&2; exit 2 ;;
esac

host="$(rustc -vV | sed -n 's/^host: //p')"
case "$host" in
  *-windows-*) host_platform="windows" ;;
  *-darwin*) host_platform="macos" ;;
  *-linux*) host_platform="linux" ;;
  *) echo "this script does not know the host $host" >&2; exit 2 ;;
esac
suffix=""
[[ "$host_platform" == "windows" ]] && suffix=".exe"

if [[ -z "$targets" ]]; then
  # A peer runs this host's architecture: what changes across a desktop is the operating
  # system, not the CPU, so only the OS part of each triple is decided here. The spelling
  # is per OS: MinGW for an x86 Windows target, the LLVM-target flavour for an ARM one,
  # and musl for Linux, whose libc is static and needs nothing from the peer. See
  # `docs/notes/server-remote.md`.
  arch="${host%%-*}"
  # The Windows spelling of the peer triple: MinGW for the x86 architectures, whose
  # import libraries rust ships in the toolchain. An ARM Windows target
  # (`*-pc-windows-gnullvm`) links against a MinGW aarch64 library set rust does not
  # ship -- measured, its `self-contained` directory holds `crt2.o` and `dllcrt2.o`
  # only, and zig carries no aarch64 Windows libraries either -- so it is built only
  # when `--targets` names it on a machine that has them.
  windows_triple=""
  case "$arch" in
    x86_64 | i686) windows_triple="$arch-pc-windows-gnu" ;;
  esac
  case "$host_platform" in
    windows) targets="$arch-unknown-linux-musl" ;;
    linux) targets="$windows_triple" ;;
    macos) targets="$arch-unknown-linux-musl${windows_triple:+,$windows_triple}" ;;
  esac
  if [[ -z "$targets" ]]; then
    echo "no peer this host can build for its architecture; --targets names one" >&2
  fi
fi
IFS=', ' read -r -a target_list <<<"$targets"
[[ ${#target_list[@]} -eq 1 && -z "${target_list[0]}" ]] && target_list=()

mkdir -p "$out/$profile_dir"
[[ -n "$manifest" ]] || manifest="$out/manifest.tsv"
mkdir -p "$(dirname "$manifest")"
: >"$manifest"

emit() { printf '%s\t%s\n' "$1" "$2" >>"$manifest"; }

echo "payload: profile $profile, host $host, remote targets: ${target_list[*]:-none}"

# The local five, for this platform.
if [[ "$build_local" == 1 ]]; then
  echo "== this platform's programs"
  CARGO_TARGET_DIR="$target_dir" "$cargo" build --profile "$profile" \
    -p gongga-server -p gongga-tui -p gongga-client -p gongga-relay --bins
  for name in gongga-server gongga-runner gongga-relay gongga-client gongga-tui; do
    source="$target_dir/$profile_dir/$name$suffix"
    [[ -f "$source" ]] || {
      echo "the local build did not produce $source" >&2
      exit 1
    }
    cp -f "$source" "$out/$profile_dir/$name$suffix"
    emit "$name" "$out/$profile_dir/$name$suffix"
  done
fi

# The remote pair, for every target asked for.
if [[ "$build_remote" == 1 && ${#target_list[@]} -gt 0 ]]; then
  tools="$root/.dev/tools"
  mkdir -p "$tools"

  zig_version="0.17.1"
  index="$tools/zig-index.json"
  if [[ ! -s "$index" ]]; then
    curl -sSL --retry 3 -o "$index" https://ziglang.org/download/index.json
  fi

  # Which archive this host takes, and what it must hash to: zig publishes both, and
  # reading them beats a table that would have to be kept in step with every release.
  zig_arch="$(uname -m)"
  case "$zig_arch" in
    x86_64 | amd64) zig_arch="x86_64" ;;
    arm64 | aarch64) zig_arch="aarch64" ;;
  esac
  zig_platform="$zig_arch-$host_platform"
  read -r zig_archive zig_sum <<<"$(python - "$index" "$zig_version" "$zig_platform" <<'PY'
import json, sys
index, version, platform = sys.argv[1], sys.argv[2], sys.argv[3]
entry = json.load(open(index)).get(version, {})
tarball = entry.get(platform, {})
url, shasum = tarball.get("tarball", ""), tarball.get("shasum", "")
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
    found="$(find "$tools/unpack" -maxdepth 1 -mindepth 1 -type d | head -1)"
    rm -rf "$zig_root"
    mv "$found" "$zig_root"
    rm -rf "$tools/unpack"
  fi

  # The linker for a cross target: rustup's `rust-lld`, which links every flavour and
  # adds no startup objects of its own -- what makes it usable beside the sysroot's
  # `rcrt1.o`. rustc chooses it by flavour only on nightly, so it is copied under the
  # name an ELF linker answers to and `linker-flavor=ld` is passed alongside.
  lld_source="$(rustc --print sysroot)/lib/rustlib/$host/bin/rust-lld"
  [[ -x "$lld_source" ]] || lld_source="$lld_source.exe"
  lld="$tools/ld.lld"
  [[ "$host_platform" == "windows" ]] && lld="$tools/ld.lld.exe"
  if [[ -x "$lld_source" ]]; then
    cp -f "$lld_source" "$lld"
  fi

  # The target-specific compiler, archiver and linker, in the spelling the tools
  # read. `zig cc` is the linker for a MinGW target: rust-lld's `ld.lld` name is the
  # ELF driver and does not emit PE. For a peer's platform this leaves the C
  # compiler on the same wrapper, which is what cc-rs already wants.
  cross_env() {
    local target="$1"
    local underscored="${target//-/_}"
    local zig_target="${target/-unknown-/-}"
    zig_target="${zig_target/-pc-/-}"
    # `gnullvm` is Rust's spelling of an LLVM-target Windows build; zig calls it `gnu`.
    zig_target="${zig_target/-gnullvm/-gnu}"
    case "$target" in
      *-linux-*) peer_os="linux" ;;
      *-windows-*) peer_os="windows" ;;
      *) echo "$target is not a cross target this script can link" >&2; exit 2 ;;
    esac
    case "$target" in
      x86_64-*) peer_arch="x86_64" ;;
      aarch64-*) peer_arch="aarch64" ;;
      i686-*) peer_arch="x86" ;;
      *) echo "unknown architecture in $target" >&2; exit 2 ;;
    esac
    peer_tag="$peer_os-$peer_arch"
    rustup target add "$target" >/dev/null 2>&1 || true
    if [[ "$host_platform" == "windows" ]]; then
      local zig_cli
      zig_cli="$(cygpath -w "$zig" 2>/dev/null || printf %s "$zig")"
      export ZIG="$zig_cli" ZIG_TARGET="$zig_target"
      export "CC_$underscored=$root/scripts/zig_cc.cmd"
      export "AR_$underscored=$root/scripts/zig_ar.cmd"
    else
      mkdir -p "$tools/bin"
      local cc_link="$tools/bin/${zig_arch}-$peer_os-gcc"
      local ar_link="$tools/bin/${zig_arch}-$peer_os-ar"
      cat >"$cc_link" <<SH
#!/bin/sh
exec "$zig" cc -target $zig_target "\$@"
SH
      cat >"$ar_link" <<SH
#!/bin/sh
exec "$zig" ar "\$@"
SH
      chmod +x "$cc_link" "$ar_link"
      export "CC_$underscored=$cc_link"
      export "AR_$underscored=$ar_link"
    fi
    local upper
    upper="$(printf %s "$underscored" | tr '[:lower:]' '[:upper:]')"
    if [[ "$peer_os" == "windows" && "$host_platform" != "windows" ]]; then
      export "CARGO_TARGET_${upper}_LINKER=$tools/bin/${zig_arch}-windows-gcc"
    else
      export "CARGO_TARGET_${upper}_LINKER=$lld"
    fi
  }

  # The mbx C shim answers a cross target with the host's own compiler; the
  # cross build wants the wrapper this script exports instead.
  export MBX_CC=false

  for target in "${target_list[@]}"; do
    cross_env "$target"
    echo "== $target ($peer_tag)"
    CARGO_TARGET_DIR="$target_dir" "$cargo" build --profile "$profile" \
      --target "$target" -p gongga-server -p gongga-relay \
      --bin gongga-runner --bin gongga-relay
    # The built name carries the target's suffix; the placed name carries this
    # host's, because that is the name `remote::pick` reads beside this build.
    target_suffix=""
    case "$target" in
      *-windows-*) target_suffix=".exe" ;;
    esac
    for name in gongga-runner gongga-relay; do
      source="$target_dir/$target/$profile_dir/$name$target_suffix"
      [[ -f "$source" ]] || {
        echo "the cross build did not produce $source" >&2
        exit 1
      }
      cp -f "$source" "$out/$profile_dir/$name.$peer_tag$suffix"
      emit "$name.$peer_tag" "$out/$profile_dir/$name.$peer_tag$suffix"
    done
  done
fi

echo "payload: $(wc -l <"$manifest" | tr -d ' ') program(s) in $out/$profile_dir"
echo "manifest: $manifest"
