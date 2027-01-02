#!/usr/bin/env bash
# SPEC's Goal, on real processes: a goal keeps starting turns until it is paused, and a
# failed or interrupted turn pauses it instead of repeating. One home, two fake endpoints
# (one healthy, one that refuses by model name), one line of verdict.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/goal-home"
log="$work/goal.log"
roster="$work/goal-roster.toml"
# The content this build needs: a worktree's own `ship/` is empty, so a run there names
# the checkout that holds it.
ship_src=${GONGGA_SHIP_URL:-$root/ship}
started=$(date +%s)

fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }
[[ -e "$ship_src/.git" ]] || { echo "no content checkout at $ship_src" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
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

# One answer out of the home's database. Windows text mode ends a line with CRLF and a
# `$(...)` strips only the LF, so the CR is taken off here.
q() {
  "$root/scripts/uv-python.sh" - "$home" "$1" 2>/dev/null <<'PY' | tr -d '\r'
import sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}/gongga.db?mode=ro", uri=True)
for row in c.execute(sys.argv[2]):
    print("|".join("" if v is None else str(v) for v in row))
PY
}

port=$(free_port)
good_port=$(free_port)
bad_port=$(free_port)
key="goal-key"
http_endpoint=""
server_pid=""
sup=""
fake_pids=""
cleanup() {
  for pid in "$server_pid" "$sup" $fake_pids; do
    [[ -n "$pid" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  rm -f "$work"/goal-fake*.pid
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home"; mkdir -p "$home"
export GONGGA_SHIP_URL="$(native "$ship_src")"
git clone --quiet --no-hardlinks "$ship_src" "$home/ship"
# The template under test may be an uncommitted edit of the content repo: lay the
# working tree's config over the clone, which is the file a server reads.
cp "$ship_src/config/config.toml" "$home/ship/config/config.toml"
export GONGGA_DISK_LOW_MB=0
: > "$log"

cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Served flash"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$good_port/v1"

  [[provider.model]]
  id = "goal-flash"
  name = "Goal Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0, cache_read = 0, output = 0 }

[[provider]]
id = "broken"
name = "Refusing"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$bad_port/v1"

  [[provider.model]]
  id = "goal-broken"
  name = "Goal Broken"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0, cache_read = 0, output = 0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export FAKE_API_KEY=sk-fake

# Each pid is written by the program itself: Git Bash's `$!` is an MSYS number, and a
# `taskkill` on it ends a different process.
start_fake() { # pidfile, port, extra env...
  local pidfile=$1 port=$2; shift 2
  env "$@" FAKE_LLM_DUMP="$work/goal-dump-$port.jsonl" \
    "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
    "$pidfile" "$root/scripts/fake_llm.py" "$port" >"$work/goal-fake-$port.log" 2>&1 &
  local i; for i in $(seq 1 50); do [[ -s "$pidfile" ]] && break; sleep 0.2; done
  fake_pids="$fake_pids $(cat "$pidfile" 2>/dev/null)"
  wait_tcp "$port" || { echo "a fake endpoint never answered on 127.0.0.1:$port" >&2; exit 1; }
}
start_fake "$work/goal-fake-good.pid" "$good_port"
start_fake "$work/goal-fake-bad.pid" "$bad_port" FAKE_LLM_FAIL_MODEL=goal-broken

# The command line reaches the server over its HTTP door (`--server` is GONGGA_HTTP).
cli() { bash "$home/bin/gongga-cli" --home "$home" --server "$http_endpoint" --key "$key" "$1"; }

start_server() { # home, port, log
  local home=$1 port=$2 log=$3 i
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME \
    -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI \
    -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_API_KEY_ENV GONGGA_KEY="$key" \
    "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
  for i in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
  grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || return 1
  for i in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
  http_endpoint=$(tr -d '
' < "$home/server.http" 2>/dev/null || true)
  [[ -n "$http_endpoint" ]] || return 1
  server_pid=$(child_pid); sup=$(parent_of "$server_pid")
  for i in $(seq 1 100); do cli '{"name":"ls_session","args":{}}' >/dev/null 2>&1 && return 0; sleep 0.2; done
  return 1
}

start_server "$home" "$port" "$log" || { echo "the server never answered a dial" >&2; exit 1; }
printf '  server=%s fakes=%s ports=%s/%s\n' "$server_pid" "$fake_pids" "$good_port" "$bad_port"

goal_turns() { q "select count(*) from events where kind = 'goal_turn' and session_id = (select id from sessions where name = '$1')"; }
goal_state() { q "select state from goals where session_id = (select id from sessions where name = '$1')"; }
pauses() { q "select count(*) from events where kind = 'goal_paused' and session_id = (select id from sessions where name = '$1')"; }
# A goal that stopped is one whose turn count stops growing.
settle() {
  local name=$1 seen="" now i=0
  for i in $(seq 1 80); do
    now=$(goal_turns "$name"); [[ "$now" == "$seen" ]] && return 0
    seen=$now; sleep 0.5
  done
  return 0
}

# --- (a) a running goal keeps starting turns ---
cli '{"name":"set_session","args":{"id":"goal/a","config":{"model_config":{"model":"fake/goal-flash"}}}}' >/dev/null
cli '{"name":"set_goal","args":{"session":"goal/a","prompt":"count to ten, one number per turn"}}' >/dev/null
# A fake endpoint answers instantly, so this goal would spin; watch for the second turn
# and pause it at once -- that is the whole claim of (a).
turns_a=0
for _ in $(seq 1 60); do
  turns_a=$(goal_turns goal/a); [[ "${turns_a:-0}" -ge 2 ]] && break; sleep 0.3
done
[[ "${turns_a:-0}" -ge 2 ]]
ok "(a) a running goal starts turn after turn (${turns_a:-0})" $?
[[ "$(goal_state goal/a)" == "running" ]]
ok "(a) the goal is still running: no turn paused it" $?

# --- (b) pause stops the chain ---
cli '{"name":"set_goal","args":{"session":"goal/a","paused":true}}' >/dev/null
sleep 1
before=$(goal_turns goal/a); sleep 4; after=$(goal_turns goal/a)
[[ "$before" == "$after" ]]
ok "(b) a paused goal starts no turn ($before stayed $after)" $?
[[ "$(goal_state goal/a)" == "paused" ]]
ok "(b) the stored state is paused" $?

# --- (c) continuing a paused goal starts its next turn at once ---
cli '{"name":"set_goal","args":{"session":"goal/a","paused":false}}' >/dev/null
resumed=$after
for _ in $(seq 1 60); do
  resumed=$(goal_turns goal/a); [[ "${resumed:-0}" -gt $after ]] && break; sleep 0.5
done
[[ "${resumed:-0}" -gt $after ]]
ok "(c) paused=false starts the next turn ($after -> ${resumed:-0})" $?

# --- (c2) the switch defaults to false: a call that omits it starts the next turn ---
cli '{"name":"set_goal","args":{"session":"goal/a","paused":true}}' >/dev/null
sleep 1
[[ "$(goal_state goal/a)" == "paused" ]]
ok "(c2) a stated true pauses the goal" $?
paused_at=$(goal_turns goal/a)
cli '{"name":"set_goal","args":{"session":"goal/a","prompt":"count to ten, one number per turn"}}' >/dev/null
for _ in $(seq 1 60); do [[ "$(goal_turns goal/a)" -gt "$paused_at" ]] && break; sleep 0.5; done
[[ "$(goal_state goal/a)" == "running" ]]
ok "(c2) omitting paused resumes it" $?
[[ "$(goal_turns goal/a)" -gt "$paused_at" ]]
ok "(c2) and starts a turn ($paused_at -> $(goal_turns goal/a))" $?

# --- (d) interrupt_session pauses the goal instead of letting it start again ---
cli '{"name":"interrupt_session","args":{"id":"goal/a"}}' >/dev/null
for _ in $(seq 1 30); do [[ "$(goal_state goal/a)" == "paused" ]] && break; sleep 0.5; done
[[ "$(goal_state goal/a)" == "paused" ]]
ok "(d) interrupt_session paused the goal" $?
[[ "$(pauses goal/a)" -ge 1 ]]
ok "(d) the pause is a row in the log" $?
before=$(goal_turns goal/a); sleep 4; after=$(goal_turns goal/a)
[[ "$before" == "$after" ]]
ok "(d) and no turn followed it ($before stayed $after)" $?

# --- (e) delete drops the goal ---
cli '{"name":"del_goal","args":{"session":"goal/a"}}' >/dev/null
[[ -z "$(goal_state goal/a)" ]]
ok "(e) del_goal removed the row" $?

# --- (f) a failed turn pauses the goal ---
cli '{"name":"set_session","args":{"id":"goal/b","config":{"model_config":{"model":"broken/goal-broken"}}}}' >/dev/null
cli '{"name":"set_goal","args":{"session":"goal/b","prompt":"do the work"}}' >/dev/null
for _ in $(seq 1 60); do [[ "$(pauses goal/b)" -ge 1 ]] && break; sleep 0.5; done
[[ "$(goal_state goal/b)" == "paused" ]]
ok "(f) a failed turn paused the goal" $?
[[ "$(pauses goal/b)" -ge 1 ]]
ok "(f) the failure is named in the log" $?
before=$(goal_turns goal/b); sleep 4; after=$(goal_turns goal/b)
[[ "$before" == "$after" ]]
ok "(f) and the goal stopped ($before stayed $after)" $?

# --- (g) a restart continues a goal that was left running ---
cli '{"name":"set_session","args":{"id":"goal/c","config":{"model_config":{"model":"fake/goal-flash"}}}}' >/dev/null
cli '{"name":"set_goal","args":{"session":"goal/c","prompt":"keep counting"}}' >/dev/null
for _ in $(seq 1 60); do [[ "$(goal_turns goal/c)" -ge 1 ]] && break; sleep 0.3; done
cli '{"name":"set_goal","args":{"session":"goal/c","paused":true}}' >/dev/null
sleep 1
turns_c=$(goal_turns goal/c)
cli '{"name":"set_goal","args":{"session":"goal/c","paused":false}}' >/dev/null
sleep 1
# The stop: this home's own pids -- the watch dog first, or it starts the child again
# and the home stays locked.
for pid in "$sup" "$server_pid"; do
  [[ -n "$pid" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
done
for _ in $(seq 1 150); do [[ -z "$(child_pid)" ]] && break; sleep 0.2; done
restart_log="$work/goal-restart.log"
: > "$restart_log"
port=$(free_port)
start_server "$home" "$port" "$restart_log" || { echo "the restarted server never dialled" >&2; exit 1; }
for _ in $(seq 1 60); do
  [[ "$(goal_turns goal/c)" -gt "$turns_c" ]] && break; sleep 0.5
done
[[ "$(goal_turns goal/c)" -gt "$turns_c" ]]
ok "(g) a restart continues a running goal ($turns_c -> $(goal_turns goal/c))" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then
  printf 'PASS · goal · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · goal · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1
fi