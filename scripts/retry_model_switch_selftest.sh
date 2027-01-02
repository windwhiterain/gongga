#!/usr/bin/env bash
# A session whose request is retrying, sent on another model, is re-sent there at
# once and its retry ladder starts over: the wait that was pending is cut, the
# first rung after the change is the base delay again, nothing the old model's
# attempt wrote is kept, and a model that answers ends the turn.
#
# One home, two fake endpoints -- one answering 500 for ever, one serving -- and
# one server for the whole run. One line of verdict at the end; `-v` prints what
# each scenario saw.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/retry-home"
log="$work/retry.log"
live_dump="$work/retry-live-dump.jsonl"
roster="$work/retry-roster.toml"
verbose=${1:-}
started=$(date +%s)

# The ladder the scenarios step on, so a rung is long enough to be cut and short
# enough to watch: 800ms, then 1600, then 3200.
base_ms=800

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
parent_of() {
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ParentProcessId" 2>/dev/null | tr -d '\r\n'
}
# Every process serving THIS home: identity is the home in the command line,
# never the image name -- other servers share that.
serving_home() {
  local win; win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  local posix; posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_tcp() { for _ in $(seq 1 100); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
now_ms() { "$root/scripts/uv-python.sh" -c 'import time;print(int(time.time()*1000))'; }

# Read-only rows out of the home's database: the evidence is what was stored.
q() {
  "$root/scripts/uv-python.sh" - "$home" "$1" <<'PY'
import sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}/gongga.db?mode=ro", uri=True)
for row in c.execute(sys.argv[2]):
    print("|".join("" if v is None else str(v) for v in row))
PY
}
poll() { local i; for i in $(seq 1 "${3:-150}"); do [[ "$(q "$1")" == *"$2"* ]] && return 0; sleep 0.2; done; return 1; }
# Poll a file for a line matching a pattern; `grep -q` on the end of a pipeline
# would read its own early exit as a failure under pipefail.
poll_file() { local i; for i in $(seq 1 "${3:-150}"); do if grep -E "$2" "$1" >/dev/null 2>&1; then return 0; fi; sleep 0.1; done; return 1; }
count_file() { grep -cE "$1" "$2" 2>/dev/null || true; }
# The milliseconds between the last line matching one pattern and the first later
# line matching another: the log's own clock, so a client's startup is not counted.
gap_ms() {
  "$root/scripts/uv-python.sh" - "$log" "$1" "$2" <<'PY'
import datetime, re, sys
log, first, second = sys.argv[1:4]
lines = open(log, encoding="utf-8", errors="replace").read().splitlines()
def at(line):
    found = re.match(r"(\d{4}-\d\d-\d\dT[\d:.]+)Z", line)
    return datetime.datetime.fromisoformat(found.group(1)) if found else None
before = max(i for i, line in enumerate(lines) if first in line)
after = min(i for i, line in enumerate(lines) if second in line and i > before)
print(int((at(lines[after]) - at(lines[before])).total_seconds() * 1000))
PY
}

port=$(free_port)
dead_port=$(free_port)
live_port=$(free_port)
key="retry-selftest-key"
server_pid=""
sup=""
dead_pid=""
live_pid=""
cleanup() {
  for pid in $(serving_home) "$server_pid" "$sup"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  for pid in "$dead_pid" "$live_pid"; do
    alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1
  done
  rm -f "$work/retry-dead.pid" "$work/retry-live.pid"
  sleep 1
  # Busy files mean a process still holds the home; say so instead of hiding it.
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

left=$(serving_home)
if [[ -n "${left// /}" ]]; then
  echo "a previous run left $(echo $left) serving $home; stopping it" >&2
  for pid in $left; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 2
fi
mkdir -p "$work"
rm -rf "$home"; mkdir -p "$home"
# The checkout under test, not the running home: a worktree has its own submodule.
export GONGGA_SHIP_URL="$(native "$root/ship")"
git clone --quiet --no-hardlinks "$root/ship" "$home/ship"
# This home's own content config, not the checkout's: the ladder is short enough to
# watch and long enough to cut. The environment cannot say it, because the file does.
"$root/scripts/uv-python.sh" - "$home/ship/config/config.toml" "$base_ms" <<'PY'
import re, sys
path, base = sys.argv[1], sys.argv[2]
text = open(path, encoding="utf-8").read()
text = re.sub(r"(?m)^retry_base_ms = \d+$", f"retry_base_ms = {base}", text)
open(path, "w", encoding="utf-8", newline="\n").write(text)
PY
export GONGGA_DISK_LOW_MB=0
: > "$log"; : > "$live_dump"

# The first provider is the one the startup probe asks, so it is the endpoint that
# answers; the two models under test are the ones that keep failing. File order is
# the candidate order.
cat > "$roster" <<TOML
[[provider]]
id = "live"
name = "Served"
key_env = "LIVE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$live_port/v1"

  [[provider.model]]
  id = "live-flash"
  name = "Served Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

[[provider]]
id = "dead"
name = "Answering 500"
key_env = "DEAD_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$dead_port/v1"

  [[provider.model]]
  id = "dead-a"
  name = "Dead A"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

  [[provider.model]]
  id = "dead-b"
  name = "Dead B"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export LIVE_API_KEY=sk-live
export DEAD_API_KEY=sk-dead

# The dead endpoint answers 500 to everything: a provider's bad minute, which the
# harness retries. The live one serves, and its dump names the model it was asked on.
env FAKE_LLM_STATUS=500 \
  "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/retry-dead.pid" "$root/scripts/fake_llm.py" "$dead_port" >"$work/retry-dead.log" 2>&1 &
env FAKE_LLM_DUMP="$(native "$live_dump")" \
  "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/retry-live.pid" "$root/scripts/fake_llm.py" "$live_port" >"$work/retry-live.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/retry-dead.pid" && -s "$work/retry-live.pid" ]] && break; sleep 0.2; done
dead_pid=$(cat "$work/retry-dead.pid" 2>/dev/null)
live_pid=$(cat "$work/retry-live.pid" 2>/dev/null)
wait_tcp "$dead_port" || { echo "the dead endpoint never answered on 127.0.0.1:$dead_port" >&2; exit 1; }
wait_tcp "$live_port" || { echo "the live endpoint never answered on 127.0.0.1:$live_port" >&2; exit 1; }

cli() { bash "$home/bin/gongga-cli" --home "$home" --server "127.0.0.1:$port" --key "$key" "$1"; }

# Ready means the greeting answers, not that the lock exists: the lock is claimed
# before the home is migrated and the content fetched.
start_server() {
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
    -u GONGGA_API_KEY_ENV GONGGA_KEY="$key" \
    "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
  local i
  for i in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
  for i in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
  grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || { echo "the server never listened on 127.0.0.1:$port" >&2; return 1; }
  server_pid=$(child_pid); sup=$(parent_of "$server_pid")
  for i in $(seq 1 100); do cli '{"name":"ls_session","args":{}}' >/dev/null 2>&1 && return 0; sleep 0.2; done
  echo "the server never answered a dial" >&2; return 1
}
stop_server() {
  cli '{"name":"cancel","args":{}}' >/dev/null 2>&1
  local i
  for i in $(seq 1 100); do alive "$server_pid" || break; sleep 0.2; done
  alive "$server_pid" && { echo "the server did not stop" >&2; return 1; }
  server_pid=""; sup=""
}

start_server || exit 1
say "server=$server_pid dead=$dead_pid live=$live_pid port=$port"

# --- (a) a rejected provider climbs the ladder ---
cli '{"name":"set_session","args":{"id":"retry/a","config":{"model_config":{"model":"dead/dead-a"}}}}' >/dev/null
cli '{"name":"send_message","args":{"session":"retry/a","message":"an answer, please"}}' >/dev/null
rung() { count_file "delay_ms=$1\b" "$log"; }
for _ in $(seq 1 200); do [[ "$(rung 800)" -ge 1 ]] && break; sleep 0.1; done
[[ "$(rung 800)" -ge 1 ]]
ok "(a) the first attempt fails and the base delay is announced" $?
for _ in $(seq 1 200); do [[ "$(rung 1600)" -ge 1 ]] && break; sleep 0.1; done
[[ "$(rung 1600)" -ge 1 ]]
ok "(a) the second rung is twice the first" $?
# The third rung is the one the model change has to cut.
for _ in $(seq 1 200); do [[ "$(rung 3200)" -ge 1 ]] && break; sleep 0.1; done
[[ "$(rung 3200)" -ge 1 ]]
ok "(a) the third rung is twice the second" $?

# --- (b) another model is re-sent at once, on the ladder's first rung ---
cut_points=$(count_file "the model changed while the request retried" "$log")
cli '{"name":"set_session","args":{"id":"retry/a","config":{"model_config":{"model":"dead/dead-b"}}}}' >/dev/null
saw_change=1
for _ in $(seq 1 60); do
  [[ "$(count_file "the model changed while the request retried" "$log")" -gt "$cut_points" ]] && { saw_change=0; break; }
  sleep 0.05
done
ok "(b) the change is announced" $saw_change
saw_rung=1
for _ in $(seq 1 60); do [[ "$(rung 800)" -gt 1 ]] && { saw_rung=0; break; }; sleep 0.05; done
ok "(b) the new model is tried and the ladder starts over at the base delay" $saw_rung
# The wait this cut was 3200ms. The log's own clock says how long the server took
# from announcing that rung to re-sending: anything under the rung is a cut wait.
cost=$(gap_ms "delay_ms=3200" "the model changed while the request retried")
say "(b) the rung of 3200ms was cut ${cost}ms in"
[[ "$cost" -lt 3200 ]]
ok "(b) it landed inside the rung the old model was waiting out" $?
# And the re-send itself is the server's own work: from the moment it noticed the
# change to the moment it put the request on the wire.
resent=$(gap_ms "the model changed while the request retried" "model request: sending")
say "(b) the request went out ${resent}ms after the change was noticed"
[[ "$resent" -lt 200 ]]
ok "(b) the request was re-sent at once, not at the next rung" $?
[[ "$(count_file "delay_ms=1600" "$log")" -ge 1 ]]
ok "(b) the ladder kept climbing after the change" $?
[[ -z "$(q "select name from sessions where name like 'retry/a/dream/%'")" ]]
ok "(b) no dreamer was forked by the retry" $?

# --- (c) a model that answers ends the turn, and the old model's rows are gone ---
cli '{"name":"set_session","args":{"id":"retry/a","config":{"model_config":{"model":"live/live-flash"}}}}' >/dev/null
poll "select status from sessions where name = 'retry/a'" "idle"
ok "(c) the turn ends on the model that answers" $?
poll "select content from messages m join sessions s on m.session_id = s.id where s.name = 'retry/a' and m.content like '%hello from the fake model%'" "hello from the fake model"
ok "(c) its answer is in the transcript" $?
[[ "$(grep -c 'live-flash' "$live_dump" 2>/dev/null || true)" -ge 1 ]]
ok "(c) the served endpoint was asked for the model the session moved to" $?
[[ "$(q "select count(*) from messages m join sessions s on m.session_id = s.id where s.name = 'retry/a' and m.kind = 'tool_call'")" == "0" ]]
ok "(c) nothing the failing attempts wrote survived" $?
[[ "$(grep -c 'a superseded attempt.s rows stayed' "$log" 2>/dev/null || true)" == "0" ]]
ok "(c) the superseded rows were dropped, not left" $?

stop_server || exit 1

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then
  printf 'PASS · retry-model-switch · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · retry-model-switch · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1
fi