#!/usr/bin/env bash
# A request a provider refuses for a spent allowance is parked on the account's
# own clock: the roster's reader is asked, the reset instant it states is waited
# for, a reading that states none parks the request for the hourly poll, and a
# provider publishing no reader fails the turn instead of waiting.
#
# One home, five fake endpoints and one server for the whole run:
#   live     -- the endpoint the startup probe asks, and the one that serves.
#   spent    -- 402 once, then serves; its reader states a reset in six seconds.
#   blind    -- 402 once; its reader states a spent window and no instant.
#   wording  -- 429 with `insufficient_balance`, which is a spent allowance too.
#   noreader -- 402 once; its roster entry publishes no reader at all.
#
# One line of verdict at the end; `-v` prints what each scenario saw.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/quota-home"
log="$work/quota.log"
roster="$work/quota-roster.toml"
reader_reset="$work/quota-reader-reset.py"
reader_blind="$work/quota-reader-blind.py"
reset_secs=6
verbose=${1:-}
keep=${2:-}
started=$(date +%s)

# Short enough that a ladder rung would announce itself inside any scenario's
# window; no scenario may produce one.
base_ms=300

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
live_port=$(free_port)
spent_port=$(free_port)
blind_port=$(free_port)
wording_port=$(free_port)
noreader_port=$(free_port)
key="quota-selftest-key"
server_pid=""
sup=""
pids=()
cleanup() {
  for pid in $(serving_home) "$server_pid" "$sup"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  for pid in "${pids[@]:-}"; do
    alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1
  done
  sleep 1
  # Busy files mean a process still holds the home; say so instead of hiding it.
  if [[ "$keep" == "--keep" ]]; then
    echo "kept $home" >&2
  else
    rm -rf "$home" || echo "note: $home is still held by a process" >&2
  fi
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
export GONGGA_SHIP_URL="$(native "$root/ship")"
git clone --quiet --no-hardlinks "$root/ship" "$home/ship"
# This home's own content config, not the checkout's.
"$root/scripts/uv-python.sh" - "$home/ship/config/config.toml" "$base_ms" <<'PY'
import re, sys
path, base = sys.argv[1], sys.argv[2]
text = open(path, encoding="utf-8").read()
text = re.sub(r"(?m)^retry_base_ms = \d+$", f"retry_base_ms = {base}", text)
open(path, "w", encoding="utf-8", newline="\n").write(text)
PY
export GONGGA_DISK_LOW_MB=0
: > "$log"

# The two readings a provider can print. The first names an instant six seconds
# ahead, which is the only way to watch a wait for a reset end without waiting a
# month for a real one; the second names a spent window and no instant at all.
cat > "$reader_reset" <<PY
import datetime, json
ahead = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=$reset_secs)
print(json.dumps({"windows": [{"name": "5h", "remaining": 0, "capacity": 100,
  "resets_at": ahead.strftime("%Y-%m-%dT%H:%M:%S.000Z")}]}))
PY
cat > "$reader_blind" <<'PY'
import json
print(json.dumps({"windows": [{"name": "5h", "remaining": 0, "capacity": 100}]}))
PY
reader_reset_w=$(native "$reader_reset")
reader_blind_w=$(native "$reader_blind")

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
  id = "live-a"
  name = "Served"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

[[provider]]
id = "spent"
name = "Refuses until its window refills"
key_env = "SPENT_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$spent_port/v1"

  [[provider.quota_query]]
  id = "plan"
  unit = "percent-left"
  script = "$reader_reset_w"

  [[provider.model]]
  id = "spent-a"
  name = "Spent A"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

[[provider]]
id = "blind"
name = "Refuses and states no reset"
key_env = "BLIND_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$blind_port/v1"

  [[provider.quota_query]]
  id = "plan"
  unit = "percent-left"
  script = "$reader_blind_w"

  [[provider.model]]
  id = "blind-a"
  name = "Blind A"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

[[provider]]
id = "wording"
name = "Refuses with a balance kind"
key_env = "WORDING_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$wording_port/v1"

  [[provider.quota_query]]
  id = "plan"
  unit = "percent-left"
  script = "$reader_reset_w"

  [[provider.model]]
  id = "wording-a"
  name = "Wording A"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

[[provider]]
id = "noreader"
name = "No reader at all"
key_env = "NOREADER_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$noreader_port/v1"

  [[provider.model]]
  id = "noreader-a"
  name = "No Reader A"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export LIVE_API_KEY=sk-live
export SPENT_API_KEY=sk-spent
export BLIND_API_KEY=sk-blind
export WORDING_API_KEY=sk-wording
export NOREADER_API_KEY=sk-noreader

# Each endpoint answers its own refusal once and then serves, so a wait has an
# end to reach.
fake() { # port, env assignments...
  local p=$1; shift
  env "$@" "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
    "$work/quota-$p.pid" "$root/scripts/fake_llm.py" "$p" >"$work/quota-$p.log" 2>&1 &
}
fake "$live_port"
fake "$spent_port" FAKE_LLM_STATUS=402 FAKE_LLM_STATUS_TIMES=1 FAKE_LLM_ERROR_TYPE=insufficient_quota FAKE_LLM_MESSAGE="the account cannot pay for this request"
fake "$blind_port" FAKE_LLM_STATUS=402 FAKE_LLM_STATUS_TIMES=1 FAKE_LLM_ERROR_TYPE=insufficient_quota FAKE_LLM_MESSAGE="the account cannot pay for this request"
fake "$wording_port" FAKE_LLM_STATUS=429 FAKE_LLM_STATUS_TIMES=1 FAKE_LLM_ERROR_TYPE=insufficient_balance FAKE_LLM_MESSAGE="Insufficient Balance"
fake "$noreader_port" FAKE_LLM_STATUS=402 FAKE_LLM_STATUS_TIMES=1 FAKE_LLM_ERROR_TYPE=insufficient_quota FAKE_LLM_MESSAGE="the account cannot pay for this request"
for p in "$live_port" "$spent_port" "$blind_port" "$wording_port" "$noreader_port"; do
  for _ in $(seq 1 50); do [[ -s "$work/quota-$p.pid" ]] && break; sleep 0.2; done
  pids+=("$(cat "$work/quota-$p.pid" 2>/dev/null)")
  wait_tcp "$p" || { echo "a fake endpoint never answered on 127.0.0.1:$p" >&2; exit 1; }
done
say "endpoints ${pids[*]} port=$port"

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
ask() { # session, model, message
  cli "{\"name\":\"set_session\",\"args\":{\"id\":\"$1\",\"config\":{\"model_config\":{\"model\":\"$2\"}}}}" >/dev/null
  cli "{\"name\":\"send_message\",\"args\":{\"session\":\"$1\",\"message\":\"$3\"}}" >/dev/null
}
parked() { count_file "waiting for a spent allowance" "$log"; }
sending() { count_file "model request: sending" "$log"; }

start_server || exit 1
say "server=$server_pid"

# --- (a) a stated reset instant is waited for ---
ask quota/a spent/spent-a "an answer, please"
for _ in $(seq 1 200); do [[ "$(parked)" -ge 1 ]] && break; sleep 0.1; done
ok "(a) the spent allowance parks the request" $(( $(parked) >= 1 ? 0 : 1 ))
poll "select content from messages m join sessions s on m.session_id = s.id where s.name = 'quota/a' and m.content like '%hello from the fake model%'" "hello from the fake model"
ok "(a) the request sent again after the wait is answered and kept" $?
poll "select status from sessions where name = 'quota/a'" "idle"
ok "(a) the turn ends" $?
waited=$(gap_ms "waiting for a spent allowance" "model request: sending")
say "(a) the request waited ${waited}ms, its reader stating ${reset_secs}s"
[[ "$waited" -ge 9000 ]]
ok "(a) it waited for the instant its reader stated, not for a rung" $?

# --- (b) no stated reset parks for the hourly poll, which a cancel cuts ---
ask quota/b blind/blind-a "an answer, please"
for _ in $(seq 1 200); do [[ "$(count_file 'states no reset' "$log")" -ge 1 ]] && break; sleep 0.1; done
[[ "$(count_file 'states no reset' "$log")" -ge 1 ]]
ok "(b) a reading stating no reset parks the request on the hourly poll" $?
before=$(sending)
sleep 6
[[ "$(sending)" == "$before" ]]
ok "(b) nothing is sent again inside the poll's hour" $?
began=$(date +%s%3N)
cli '{"name":"interrupt_session","args":{"id":"quota/b"}}' >/dev/null
poll "select status from sessions where name = 'quota/b'" "idle" 100
ok "(b) a cancel ends the turn at once" $?
cut_ms=$(( $(date +%s%3N) - began ))
say "(b) the turn ended ${cut_ms}ms after the interrupt"
[[ "$cut_ms" -lt 15000 ]]
ok "(b) the parked wait is the cancel's to cut, not a sleep it cannot reach" $?

# --- (c) no reader at all fails the turn instead of waiting ---
before=$(parked)
ask quota/c noreader/noreader-a "an answer, please"
poll "select m.display from messages m join sessions s on m.session_id = s.id where s.name = 'quota/c' and m.kind = 'error'" "publishes no quota reader" 200
ok "(c) the turn fails with the reason it cannot wait" $?
poll "select status from sessions where name = 'quota/c'" "error"
ok "(c) the turn ends failed rather than parked" $?
[[ "$(parked)" == "$before" ]]
ok "(c) no wait was entered for a provider nobody can measure" $?

# --- (d) a rate limit with the account's own wording is a spent allowance ---
before=$(parked)
ask quota/d wording/wording-a "an answer, please"
for _ in $(seq 1 200); do [[ "$(parked)" -gt "$before" ]] && break; sleep 0.1; done
[[ "$(parked)" -gt "$before" ]]
ok "(d) a 429 naming a balance is answered with the account's clock" $?
poll "select content from messages m join sessions s on m.session_id = s.id where s.name = 'quota/d' and m.content like '%hello from the fake model%'" "hello from the fake model"
ok "(d) the request sent again after it is answered and kept" $?
[[ "$(count_file "delay_ms=" "$log")" == "0" ]]
ok "(d) no attempt climbed the retry ladder" $?

stop_server || exit 1

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then
  printf 'PASS · quota-wait · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · quota-wait · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1
fi
