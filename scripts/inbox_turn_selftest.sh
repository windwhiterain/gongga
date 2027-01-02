#!/usr/bin/env bash
# A message that arrives while a turn is finishing is a turn of its own, on real
# processes: the finished turn ends `Done` with its `turn_end` record and its outline
# node, the message's own turn follows at once, and the client raises one notice --
# only for the stop that ends the run. Real server, a real `gongga-client` child with
# no front-end, the fake LLM streaming slowly; notices are read from GONGGA_NOTICE_DUMP,
# so a verification pops nothing on the operator's desktop.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
bin="$root/target/debug"
here="$root/scripts"
work="$root/.dev/selftest"
home="$work/inboxturn-home"
client_home="$work/inboxturn-client"
log="$work/inboxturn.log"
roster="$work/inboxturn-roster.toml"
started=$(date +%s)

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }
server_bin="$bin/gongga-server"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
client_bin="$bin/gongga-client"; [[ -x "$client_bin" ]] || client_bin="$bin/gongga-client.exe"

free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
wait_tcp() {
  for _ in $(seq 1 100); do
    "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1" && return 0
    sleep 0.2
  done
  return 1
}

# Whose processes these are: the home is the identity, never an image name. Only the pids
# whose command line names THIS run's temp home are ended, and the pattern is asserted
# non-empty first -- an empty pattern matches everything.
own_pids() {
  local home_win home_msys
  home_win=$(cygpath -m "$home" 2>/dev/null)
  home_msys=$(cygpath -u "$home" 2>/dev/null)
  [[ -n "$home_win" || -n "$home_msys" ]] || return 0
  "$root/scripts/uv-python.sh" - "$home_win" "$home_msys" <<'PY'
import subprocess, sys
# Two spellings, because a program started by bash keeps the MSYS one in its command
# line while one started by Windows keeps the drive-letter one. The pattern is never
# empty: an empty one matches every process on the machine.
want = [h for h in sys.argv[1:3] if h.strip()]
if not want:
    sys.exit(0)
out = subprocess.run(
    ["powershell", "-NoProfile", "-Command",
     "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId)|$($_.CommandLine)\" }"],
    capture_output=True, text=True).stdout
for line in out.splitlines():
    pid, _, cmd = line.strip().partition("|")
    if pid.isdigit() and any(h in cmd for h in want):
        print(pid)
PY
}

port=$(free_port)
key="inboxturn-key"
fake_pids=""
cleanup() {
  # The server's pid is its home's lock; its watch dog is that pid's parent, and the dog
  # starts the child again if it goes first.
  local server sup
  server=$(child_pid)
  if [[ -n "$server" ]]; then
    sup=$(powershell -NoProfile -Command \
      "(Get-CimInstance Win32_Process -Filter 'ProcessId=$server').ParentProcessId" 2>/dev/null | tr -d '\r\n')
    [[ -n "$sup" ]] && alive "$sup" && taskkill //PID "$sup" //T //F >/dev/null 2>&1
    alive "$server" && taskkill //PID "$server" //T //F >/dev/null 2>&1
  fi
  for pid in $(own_pids); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  for pid in $fake_pids; do alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1; done
  rm -f "$work"/inboxturn-fake*.pid
  sleep 2
  rm -rf "$home" "$client_home" || {
    sleep 2
    rm -rf "$home" "$client_home" 2>/dev/null || echo "note: a home is still held by a process" >&2
  }
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home" "$client_home"; mkdir -p "$home" "$client_home"
# A start reads its content from the checkout this repository's own `ship` is, laid over
# the home's clone: the template under test may be an uncommitted edit of the content.
main_repo=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
main_repo=$(dirname "$main_repo")
content=${GONGGA_SHIP_URL:-$main_repo/ship}
[[ -e "$content/.git" ]] || { echo "no content checkout at $content" >&2; exit 1; }
git clone --quiet --no-hardlinks "$content" "$home/ship"
cp "$content/config/config.toml" "$home/ship/config/config.toml"
export GONGGA_DISK_LOW_MB=0
: > "$log"; : > "$work/inboxturn-dump.jsonl"

cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Served flash"
key_env = "INBOXTURN_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$port/v1"

  [[provider.model]]
  id = "inbox-flash"
  name = "Inbox Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export INBOXTURN_KEY=sk-fake

# A slow answer: four pieces with a pause between them, so a message can land while the
# final step is still streaming -- the one instant the turn-end boundary is reached with
# the inbox non-empty.
env FAKE_LLM_SLOW_PIECES='part one |part two |part three |part four' FAKE_LLM_SLOW_PAUSE=0.8 \
  "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/inboxturn-fake.pid" "$root/scripts/fake_llm.py" "$port" \
  >"$work/inboxturn-fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/inboxturn-fake.pid" ]] && break; sleep 0.2; done
fake_pids="$(cat "$work/inboxturn-fake.pid" 2>/dev/null)"
wait_tcp "$port" || { echo "the fake endpoint never answered on 127.0.0.1:$port" >&2; exit 1; }

# The session is this client's own: a notice is only raised for one it holds.
cat > "$client_home/client.toml" <<'TOML'
[[client_session]]
name = "inbox/turn"
value = "true"
TOML

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME \
  -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI \
  -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_API_KEY_ENV GONGGA_KEY="$key" \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || {
  echo "the server never listened; tail of its log:" >&2; tail -6 "$log" >&2; exit 1; }

for _ in $(seq 1 300); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http=$(tr -d '\r\n' < "$home/server.http")
cli() { bash "$home/bin/gongga-cli" --home "$home" --server "$http" --key "$key" "$1"; }
for _ in $(seq 1 100); do cli '{"name":"ls_session","args":{}}' >/dev/null 2>&1 && break; sleep 0.2; done

echo "  server=$(child_pid) fake=$fake_pids port=$port"

# The drive spawns the home's own gongga-cli, whose launcher prefers GONGGA_HOME: a
# session's own home in the environment would run another home's client against this
# server. Scrubbed, so the launcher stays on the temp home it lives in.
env -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI \
  -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY \
  -u GONGGA_API_KEY_ENV -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  "$root/scripts/uv-python.sh" "$here/inbox_turn_drive.py" "$root" "$work" "$home" "$client_home" \
  "127.0.0.1:$port" "$key" "$client_bin"
result=$?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $result -eq 0 ]]; then
  printf 'PASS · inbox-turn · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · inbox-turn · %ss · %s\n' "$elapsed" "$sha"; exit 1
fi
