#!/usr/bin/env bash
# Real server + real gongga-client + real Rune desktop window lifecycle e2e.
# Isolated worktree-owned home, kernel-assigned UDP port, explicit GONGGA_KEY,
# fake local LLM endpoint (no external model call), SQLite and tree assertions,
# exact-pid cleanup and one verdict line. Writes .dev/verify/<sha>-desktop-live.json.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
python=${PYTHON:-"$root/scripts/uv-python.sh"}
exec "$python" "$root/scripts/desktop_live_selftest.py"
