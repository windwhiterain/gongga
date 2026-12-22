#!/usr/bin/env bash
# Real relay processes: `all` keeps this user's writes; `read` starts the program
# with the Windows restricted token. One server-free channel lifetime per scenario.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
sha=$(git rev-parse --short HEAD)
[[ -n "$sha" ]]
started=$(date +%s)
work="$root/.dev/relay-read-only-selftest-$$"
mkdir -p "$work"
cleanup() {
  rm -rf "$work"
}
trap cleanup EXIT

relay="$root/target/debug/gongga-relay.exe"
[[ -x "$relay" ]] || { echo "FAIL · missing $relay; run mbx build -p gongga-relay" >&2; exit 1; }

native() { cygpath -w "$1"; }
relay_w=$(native "$relay")

scenario() {
  local name=$1 read_only=$2
  local dir="$work/$name"
  mkdir -p "$dir/workspace"
  "$root/scripts/uv-python.sh" - "$dir" "$read_only" <<'PY'
import json
import os
import pathlib
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
read_only = sys.argv[2] == "read"
workspace = root / "workspace"
(workspace / "read.txt").write_text("workspace-readable", encoding="utf-8")
(workspace / "status").write_text("channel-state", encoding="utf-8")
(workspace / "rename.txt").write_text("rename-state", encoding="utf-8")
system = os.environ["SystemRoot"]
whoami = str(pathlib.Path(system) / "System32" / "whoami.exe")
quote = lambda path: subprocess.list2cmdline([str(path)])
if read_only:
    command = (
        "echo read-ok"
        f" & type {quote(workspace / 'read.txt')}"
        f" & {quote(pathlib.Path(whoami))}"
        " & powershell.exe -NoProfile -Command Write-Output powershell-ok"
        f" & echo wrong > {quote(workspace / 'denied')}"
        f" & del /q {quote(workspace / 'status')}"
        f" & move /y {quote(workspace / 'rename.txt')} {quote(workspace / 'renamed')}"
    )
else:
    command = f"echo all-ok > {quote(workspace / 'all-write')}"
words = {
    "program": str(pathlib.Path(system) / "System32" / "cmd.exe"),
    "args": ["/d", "/c", command],
    "cwd": str(workspace),
    "env": [],
    "split_streams": False,
    "build": "selftest",
}
(root / "cmd").write_text(json.dumps(words), encoding="utf-8")
(root / "in").write_bytes(b"")
PY
  local args=(--relay "$(native "$dir")" --protocol 2)
  [[ "$read_only" == read ]] && args+=(--read-only)
  "$relay_w" "${args[@]}" >"$dir/relay.log" 2>&1
  "$root/scripts/uv-python.sh" - "$dir" "$read_only" <<'PY'
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
read_only = sys.argv[2] == "read"
workspace = root / "workspace"
status = json.loads((root / "status").read_text(encoding="utf-8"))
out = (root / "out").read_text(encoding="utf-8", errors="replace")
if read_only:
    assert status["exit"] not in (None, 0), status
    assert "read-ok" in out and "workspace-readable" in out, out
    assert "powershell-ok" in out, out
    assert out.count("Access is denied") >= 3, out
    assert not (workspace / "denied").exists()
    assert (workspace / "status").read_text(encoding="utf-8") == "channel-state"
    assert (workspace / "rename.txt").exists()
    assert not (workspace / "renamed").exists()
else:
    assert status["exit"] == 0, status
    assert (workspace / "all-write").read_text(encoding="utf-8").strip() == "all-ok"
PY
}

scenario all all
scenario read read
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(native "$root/scripts/read_mode_token_probe.ps1")" \
  -OutputRoot "$(native "$work/token-probe")" >"$work/token-probe.log"
"$root/scripts/uv-python.sh" - "$work/token-probe" <<'PY'
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
result = max(root.glob("run-*/result.json"), key=lambda path: path.stat().st_mtime)
checks = json.loads(result.read_text(encoding="utf-8-sig"))["checks"]
assert checks and all(checks.values()), checks
PY
elapsed=$(( $(date +%s) - started ))
echo "PASS · ${elapsed}s · build $sha · relay all/read + 13 token checks"
