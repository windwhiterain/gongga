#!/usr/bin/env bash
# The copy a client keeps of server state is of one shape, and a greeting that
# states another shape deletes it instead of reshaping it in place.
#
# Real server, real `gongga-client`, and a client home staged between runs. Every
# claim is read off the file the client wrote: the stamp, the table shape, and one
# marker table only a deleted file loses. One line of verdict at the end; `-v`
# prints what each scenario saw.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/copy-home"
chome="$work/copy-client"
log="$work/copy-server.log"
out="$work/copy-client.log"
catalog="$work/copy-catalog.toml"
holder_pid_file="$work/copy-holder.pid"
verbose=${1:-}
started=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

server_bin="$bin/gongga-server.exe"
client_bin="$bin/gongga-client.exe"
[[ -x "$server_bin" ]] || { server_bin="$bin/gongga-server"; client_bin="$bin/gongga-client"; }
[[ -x "$server_bin" && -x "$client_bin" ]] || {
  echo "build first: cargo build" >&2; exit 1; }

# The number the build reads: the same file the server compiles in.
protocol=$(sed -n 's/^protocol = \([0-9][0-9]*\)$/\1/p' "$root/crates/server/ship.toml")
[[ -n "$protocol" ]] || { echo "no [ship] protocol in crates/server/ship.toml" >&2; exit 1; }
behind=$((protocol - 1))

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
client_pid() { [[ -s "$chome/client.lock" ]] && tr -d '\r\n' < "$chome/client.lock"; }

# The client and the process holding its stdin, by the same identity: the path
# this run gave them, never an image name shared with other runs.
own_pids() {
  local pattern win posix
  [[ -n "$chome" && -n "$holder_pid_file" ]] || return 0
  win=$(cygpath -w "$chome" 2>/dev/null || echo "$chome")
  posix=$(cygpath -m "$chome" 2>/dev/null || echo "$chome")
  for pattern in "--client-home *$posix*" "--client-home *$win*" "*copy-holder.pid*"; do
    powershell -NoProfile -Command \
      "Get-CimInstance Win32_Process | Where-Object { \$_.CommandLine -like '$pattern' } | ForEach-Object { \$_.ProcessId }" \
      2>/dev/null | tr -d '\r' | tr '\n' ' '
  done
}
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
wait_listening() { for _ in $(seq 1 300); do grep -q "gongga server listening (UDP)" "$log" 2>/dev/null && return 0; sleep 0.2; done; return 1; }

# Every process serving THIS home: the server, its watchdog, and whatever it
# started are one program, and what says they are this run's is the home in the
# command line -- never an image name, which other servers share.
serving_home() {
  local win posix
  [[ -n "$home" ]] || return 0
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

# The client's stdin is its lifetime: a pipe that never reaches EOF while a
# scenario runs, held by a process that writes its own pid down.
holder() {
  rm -f "$holder_pid_file"
  "$root/scripts/uv-python.sh" -c 'import os,sys,time
open(sys.argv[1],"w").write(str(os.getpid()))
time.sleep(120)' "$holder_pid_file"
}
stop_holder() {
  local pid
  [[ -s "$holder_pid_file" ]] || return 0
  pid=$(tr -d '\r\n' < "$holder_pid_file")
  [[ -n "${pid:-}" ]] && alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1
  rm -f "$holder_pid_file"
}

# One run of the real client against the server this run started. Readiness is the
# client's own frame: a status carrying the session count is the greeting applied,
# which is the moment the shape was compared. The run ends by itself -- the holder
# goes, the pipe closes, and the client drops its own lock.
run_client() {
  local greeted=1
  : > "$out"
  holder | "$client_bin" --home "$home" --server "127.0.0.1:$port" --key "$key" \
      --client-home "$chome" --client_only >>"$out" 2>&1 &
  for _ in $(seq 1 1500); do
    grep -q "session(s)" "$out" 2>/dev/null && { greeted=0; break; }
    sleep 0.1
  done
  stop_holder
  for _ in $(seq 1 200); do [[ ! -s "$chome/client.lock" ]] && break; sleep 0.1; done
  if [[ -s "$chome/client.lock" ]]; then
    local pid; pid=$(client_pid)
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  fi
  say "$(tail -3 "$out")"
  return "$greeted"
}

# The copy this client keeps: one endpoint's file under its own home.
copy() { compgen -G "$chome/*/state.db" | head -1; }
stamp() { [[ -s "$chome/protocol" ]] && tr -d '\r\n' < "$chome/protocol"; }
columns() {
  "$root/scripts/uv-python.sh" -c 'import sqlite3,sys
c=sqlite3.connect(sys.argv[1])
print(",".join(r[1] for r in c.execute("pragma table_info(messages)")))' "$1"
}
# A table nothing in the harness knows: a copy that is deleted loses it, and a
# copy that is kept does not.
canary() {
  local db; db=$(copy); [[ -n "$db" ]] || return 1
  "$root/scripts/uv-python.sh" -c 'import sqlite3,sys
c=sqlite3.connect(sys.argv[1])
c.execute("create table if not exists canary(mark text)")
c.execute("insert into canary values (\"kept\")")
c.commit()' "$db"
}
kept() {
  local db; db=$(copy); [[ -n "$db" ]] || return 1
  "$root/scripts/uv-python.sh" -c 'import sqlite3,sys
c=sqlite3.connect(sys.argv[1])
print(c.execute("select count(*) from sqlite_master where name=\"canary\"").fetchone()[0])' "$db" \
    | grep -qx 1
}

port=$(free_port)
cleanup() {
  local pid
  stop_holder
  pid=$(client_pid); [[ -n "${pid:-}" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  for pid in $(serving_home); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  for pid in $(own_pids); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 2
  # Busy files mean a process still holds the home; say so instead of hiding it.
  rm -rf "$home" "$chome" "$catalog" "$log" "$out" 2>/dev/null || {
    sleep 2
    rm -rf "$home" "$chome" "$catalog" "$log" "$out" 2>/dev/null \
      || echo "note: $work is still held by a process" >&2
  }
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home" "$chome"; mkdir -p "$home" "$chome"
: > "$log"

# The content a start reads: this repository's own checkout of it, so a worktree
# whose `ship` is empty still starts a server, and nothing is fetched from the net.
main_repo=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
main_repo=$(dirname "$main_repo")
content=${GONGGA_SHIP_URL:-$main_repo/ship}
[[ -e "$content/.git" ]] || { echo "no content checkout at $content" >&2; exit 1; }
git clone --quiet --no-hardlinks "$content" "$home/ship"
export GONGGA_SHIP_URL="$(cygpath -m "$content")"
export GONGGA_DISK_LOW_MB=0

cat > "$catalog" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "COPY_SELFTEST_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$catalog"
export COPY_SELFTEST_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
    -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI \
    -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 200); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
wait_listening || { echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }
key=$(tr -d '\r\n' < "$home/server.key")

# 1. A home that states nothing: its copies are of no shape anyone vouched for,
#    so the first greeting writes them again and says which shape that is.
run_client; ok "a fresh home takes the greeting" $?
[[ "$(stamp)" == "$protocol" ]]
ok "the home is stamped with the protocol the server states" $?
say "stamp=$(stamp) wanted=$protocol"
[[ -n "$(copy)" ]] && columns "$(copy)" | grep -q "index"
ok "and the copy is this build's table shape" $?
say "columns=$(columns "$(copy)")"

# 2. The same number: the copy is this shape already, so nothing is deleted.
canary; ok "a marker is written into the copy" $?
run_client; ok "the same home takes the greeting again" $?
kept; ok "a copy of the stated shape is kept" $?

# 3. One number behind: a copy of another shape is deleted, never migrated --
#    and the window's own files, which are not server state, stay.
mkdir -p "$chome/roster"; printf 'kept\n' > "$chome/roster/probe.toml"
printf '%s\n' "$behind" > "$chome/protocol"
run_client; ok "a home one protocol behind takes the greeting" $?
if kept; then ok "a copy stamped with another protocol is deleted" 1; else ok "a copy stamped with another protocol is deleted" 0; fi
[[ "$(stamp)" == "$protocol" ]] && columns "$(copy)" | grep -q "index"
ok "and the home is stamped and written again as this shape" $?
say "stamp=$(stamp) columns=$(columns "$(copy)")"
[[ -s "$chome/roster/probe.toml" ]]
ok "a window's own records outlive the copies" $?

# 4. A home with copies but no stamp: nothing says what shape they are.
rm -f "$chome/protocol"
canary
run_client; ok "a home that states no shape takes the greeting" $?
if kept; then ok "a home that states no shape has its copies deleted too" 1; else ok "a home that states no shape has its copies deleted too" 0; fi
[[ "$(stamp)" == "$protocol" ]]
ok "and it is stamped once the greeting has spoken" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(($(date +%s) - started))
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · client-copy-protocol · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · %ss · client-copy-protocol · %d check(s) · %s\n' "$elapsed" "$fails" "$sha"
  tail -20 "$log" >&2
  exit 1
fi