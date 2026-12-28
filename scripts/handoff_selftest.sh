#!/usr/bin/env bash
# Run the handoff script against the schema this checkout's server actually writes.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
python=${PYTHON:-"$root/scripts/uv-python.sh"}
tmp="$root/target/handoff-selftest"
mkdir -p "$tmp"

TMPDIR="$tmp" TMP="$tmp" TEMP="$tmp" \
  "$python" "${GONGGA_SHIP_URL:-$root/ship}/skills/handoff/test_handoff.py" \
  --schema-source "$root/crates/server/src/schema_tables.sql"
