#!/usr/bin/env bash
# The old single-target spelling of `scripts/payload.sh`.
#
#   scripts/cross_payload.sh                         # the Linux x86_64 peer
#   scripts/cross_payload.sh --target aarch64-unknown-linux-musl
#   scripts/cross_payload.sh --release --target x86_64-pc-windows-gnu
#
# It builds one peer's runner and relay and leaves them beside this build
# (`target/debug`), which is where `remote::pick` reads them. The implementation is
# `scripts/payload.sh --remote-only`; this file exists so a command and a note that
# name one target keep the same meaning, and so the cross logic is written once.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="x86_64-unknown-linux-musl"
profile="dev"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    --profile) profile="$2"; shift 2 ;;
    --release) profile="release"; shift ;;
    -h | --help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$profile" in
  dev) profile_dir="debug" ;;
  release) profile_dir="release" ;;
  *) echo "--profile must be dev or release, not $profile" >&2; exit 2 ;;
esac

exec bash "$root/scripts/payload.sh" --remote-only --profile "$profile" \
  --out "$root/target" --targets "$target" \
  --manifest "$root/target/$profile_dir/payload-manifest.tsv"
