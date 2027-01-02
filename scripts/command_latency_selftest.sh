#!/usr/bin/env bash
# A real TUI must not poll a reserved head gap once per frame.
# One verdict at the end; every process and home belongs to this run.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/command-latency-$$"
home="$work/home"
client="$work/client"
scenario="$work/scenario.txt"
output="$work/output.log"

cleanup() {
  rm -rf "$work"
}
trap cleanup EXIT

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2
  exit 1
}
[[ -x "$bin/gongga-tui.exe" || -x "$bin/gongga-tui" ]] || {
  echo "build first: cargo build" >&2
  exit 1
}

mkdir -p "$work"
cat > "$scenario" <<'SCENARIO'
label the cover
sleep-until-frame 3 30000
keys x
wait 300
expect session(s) 20000
keys /set_session main --config '{"model_config":{"model":"fake/stream-model"}}'
enter
wait 900
expect main 8000
label the head is reserved but not written yet
wait 1500
keys /ls_session
enter
wait 300
label the first message writes the head
send-message latency probe
wait 300
label a command during the stream
keys /ls_session
enter
wait 300
expect stream-three 8000
alt q
settle 4000
SCENARIO

common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
main_root=$(dirname "$common")
export GONGGA_SHIP_URL="${GONGGA_SHIP_URL:-$main_root/ship}"
export FAKE_LLM_SLOW_REASONING='|hello'
export FAKE_LLM_SLOW_PIECES='stream-one|stream-two|stream-three'
export FAKE_LLM_SLOW_PAUSE='1'

started=$("$root/scripts/uv-python.sh" -c 'import time; print(time.monotonic())')
"$root/scripts/uv-python.sh" "$root/scripts/tui_live.py" \
  --fake plain \
  --tool '' \
  --script "$scenario" \
  --home "$home" \
  --client-home "$client" \
  --frames-out "$work/frames.txt" >"$output" 2>&1

run_dir=$(sed -n 's/^run directory: //p' "$output" | tail -1)
[[ -n "$run_dir" && -f "$run_dir/server.log" ]] || {
  cat "$output" >&2
  echo "FAIL · no server log from the TUI run" >&2
  exit 1
}

"$root/scripts/uv-python.sh" - "$run_dir/server.log" "$output" "$started" "$(git -C "$root" describe --always --dirty)" <<'PY'
import re
import sys
import time
from pathlib import Path

log = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
output = Path(sys.argv[2]).read_text(encoding="utf-8", errors="replace")
pattern = re.compile(r"^(\S+).*command=(\S+).*waited=(\S+) took=(\S+)")
commands = []
for line in log.splitlines():
    match = pattern.search(line)
    if match:
        commands.append(match.groups())

created = next((i for i, row in enumerate(commands) if row[1] == "set_session"), None)
sent = next((i for i, row in enumerate(commands) if row[1] == "send_message"), None)
if created is None or sent is None:
    print(output, file=sys.stderr)
    raise SystemExit("FAIL · the TUI did not create a session and send its first message")

before = [row for row in commands[created + 1:sent] if row[1] == "get_trajectory"]
final = output.split("final grid:\n", 1)[-1]
missing = [text for text in ("instructions:", "latency probe", "stream-three", "message accepted")
           if text not in final]
elapsed = time.monotonic() - float(sys.argv[3])
if len(before) != 2 or missing:
    print(output, file=sys.stderr)
    raise SystemExit(
        f"FAIL · empty refills before the first message={len(before)} (expected 2); "
        f"missing from final frame={missing}"
    )

print(
    f"PASS · {elapsed:.2f}s · {sys.argv[4]} · "
    f"empty-refills={len(before)} · send={commands[sent][3]} · final-frame=intact"
)
PY
