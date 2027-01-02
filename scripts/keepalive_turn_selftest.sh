#!/usr/bin/env bash
# SPEC's Keep Alive, on real processes: a cache window still asks a quiet session,
# and a turn started after a timer was armed retires that timer -- the notice fires
# on the newest turn's schedule, never the stale one's, and never into a running
# turn. One home, one fake endpoint, one line of verdict; `-v` prints each scenario.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/keepalive-turn-home"
log="$work/keepalive-turn.log"
dump="$work/keepalive-turn-dump.jsonl"
roster="$work/keepalive-turn-roster.toml"
verbose=${1:-}
started=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
# The pid of a server is the one holding its home's lock, never `$!`.
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
parent_of() {
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ParentProcessId" 2>/dev/null | tr -d '\r\n'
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
now_ms() { "$root/scripts/uv-python.sh" -c 'import time;print(int(time.time()*1000))'; }

port=$(free_port)
fake_port=$(free_port)
key="keepalive-turn-key"
server_pid=""
sup=""
fake_pid=""
cleanup() {
  # Only pids this run owns: the server from its lock, its parent, the fake from
  # its own pidfile. Never an image-name sweep.
  for pid in "$server_pid" "$sup"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  rm -f "$work/keepalive-turn-fake.pid"
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home"; mkdir -p "$home"
export GONGGA_SHIP_URL="$(native "$root/ship")"
git clone --quiet --no-hardlinks "$root/ship" "$home/ship"
export GONGGA_DISK_LOW_MB=0
# A wide fire band: half the window, so the two timers' schedules are seconds apart
# and a 0.2s poll tells them apart. The tier is the window; the margin sets the band.
export GONGGA_CACHE_MARGIN_PCT=50
: > "$log"; : > "$dump"

cat > "$roster" <<TOML
[[provider]]
id = "deepseek-official"
name = "Default"
key_env = "KA_DEFAULT_KEY"
cache_ttl_tiers = { "6s" = 6 }

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "deepseek-flash"
  name = "Default Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]

[[provider]]
id = "fake"
name = "Served flash"
key_env = "FAKE_API_KEY"
cache_ttl_tiers = { "6s" = 6 }

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Served Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export KA_DEFAULT_KEY=sk-default
export FAKE_API_KEY=sk-fake
export FAKE_LLM_DUMP="$dump"

"$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/keepalive-turn-fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/keepalive-turn-fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/keepalive-turn-fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/keepalive-turn-fake.pid" 2>/dev/null)
wait_tcp "$fake_port" || { echo "the fake endpoint never answered on 127.0.0.1:$fake_port" >&2; exit 1; }

cli() { bash "$home/bin/gongga-cli" --home "$home" --server "127.0.0.1:$port" --key "$key" "$1"; }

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

start_server || exit 1
say "server=$server_pid fake=$fake_pid port=$port"

notice_events() { q "select created_at from events where kind = 'keepalive_notice' and session_id = (select id from sessions where name = '$1') order by created_at"; }
notice_count() { q "select count(*) from events where kind = 'keepalive_notice' and session_id = (select id from sessions where name = '$1')"; }

# --- (a) a quiet session still gets its one notice in the band ---
cli '{"name":"set_session","args":{"id":"ka/a","config":{"model_config":{"model":"fake/flash-fake","cache_tier":"6s"},"dream":true}}}' >/dev/null
cli '{"name":"send_message","args":{"session":"ka/a","message":"hello"}}' >/dev/null
got=""
for _ in $(seq 1 60); do got=$(notice_count ka/a); [[ "$got" -ge 1 ]] && break; sleep 0.2; done
[[ "$got" -ge 1 ]]
ok "(a) the cache window asks a quiet session" $?

# --- (b) a second turn before the band retires the first timer ---
# Turn 1 arms timer 1 (band opens ~3s after its end). A second message 1.5s later
# starts turn 2, which arms timer 2 (band opens ~3s after turn 2). The first timer
# must retire: the notice arrives on timer 2's schedule, not timer 1's. With the
# stale-timer bug the first notice lands ~1.8s after message 2; fixed, ~3.3s after.
cli '{"name":"set_session","args":{"id":"ka/b","config":{"model_config":{"model":"fake/flash-fake","cache_tier":"6s"},"dream":true}}}' >/dev/null
cli '{"name":"send_message","args":{"session":"ka/b","message":"first prompt"}}' >/dev/null
sleep 1.5
msg2_ms=$(now_ms)
cli '{"name":"send_message","args":{"session":"ka/b","message":"second prompt"}}' >/dev/null
first=""
for _ in $(seq 1 70); do first=$(notice_events ka/b | head -1); [[ -n "$first" ]] && break; sleep 0.2; done
[[ -n "$first" ]]
ok "(b) a notice still fires after the second turn" $?
# The notice must belong to timer 2: at least the lower band after message 2.
[[ -n "$first" && "$first" -ge $((msg2_ms + 2800)) ]]
ok "(b) the stale timer retired: the notice is on the newest turn's schedule" $?
[[ "$(notice_count ka/b)" == 1 ]]
ok "(b) exactly one notice, no stale double fire" $?
say "msg2=$msg2_ms first_notice=$first delta=$((first - msg2_ms))ms"

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then
  printf 'PASS · keepalive-turn · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · keepalive-turn · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1
fi