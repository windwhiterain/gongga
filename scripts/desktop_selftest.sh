#!/usr/bin/env bash
# Deterministic headless drawing checks for gongga-desktop on real wire frames.
# Stages gongga-mock-client beside the desktop, uses worktree-local homes, cleans
# its staging and writes .dev/verify/<sha>-desktop-selftest.json. One verdict line.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
python=${PYTHON:-"$root/scripts/uv-python.sh"}
exec "$python" "$root/scripts/desktop_selftest.py"
