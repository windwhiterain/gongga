#!/usr/bin/env bash
# Community content is installed once at start and refreshed only by update_agents.
#
#   A  startup syncs and links once; no second sync occurs in the observation window
#   B  update_agents fetches an upstream skill, links it and republishes Commands
#   C  an upstream commit alone does not change the checkout or a client's catalog
#
# One server lifecycle, local bare remotes, one temporary home, no LLM.
set -uo pipefail
started=$(date +%s)

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest/agents-refresh-$$"
home="$work/home"
private="$work/private"
community="$home/community"
remote="$work/agents.git"
seed="$work/seed"
ship_remote="$work/ship.git"
log="$work/server.log"
key="agents-refresh-$$"
fails=0
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep

ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() { printf '  FAIL %s\n' "$1" >&2; [[ -f "$log" ]] && tail -30 "$log" >&2; exit 1; }
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM);s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_ready() {
  for _ in $(seq 1 150); do
    [[ -s "$home/server.lock" ]] && dial_ready "$1" && return 0
    sleep 0.2
  done
  return 1
}
supervisor() {
  local pid="$1" parent
  parent=$(powershell -NoProfile -Command "(Get-CimInstance Win32_Process -Filter 'ProcessId=$pid').ParentProcessId" 2>/dev/null | tr -d '\r\n ')
  printf '%s' "$parent"
}
owns_home() {
  local pid="$1" command
  [[ "$pid" =~ ^[0-9]+$ ]] || return 1
  command=$(powershell -NoProfile -Command "(Get-CimInstance Win32_Process -Filter 'ProcessId=$pid').CommandLine" 2>/dev/null)
  [[ "$command" == *"$home"* || "$command" == *"$(native "$home")"* ]]
}
serving_home() {
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$home*' -or \$_.CommandLine -like '*--home *$(native "$home")*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
cleanup() {
  local pid parent
  pid=$(child_pid)
  if ! owns_home "$pid"; then pid=$(serving_home); fi
  if owns_home "$pid"; then
    parent=$(supervisor "$pid")
    taskkill //PID "$pid" //T //F >/dev/null 2>&1
    owns_home "$parent" && taskkill //PID "$parent" //T //F >/dev/null 2>&1
  fi
  [[ "${1:-}" == keep ]] && { echo "note: kept $work"; return; }
  for _ in $(seq 1 10); do rm -rf "$work" 2>/dev/null; [[ -d "$work" ]] || break; sleep 0.5; done
  [[ -d "$work" ]] && echo "note: $work is still held" >&2
}
trap 'cleanup "$keep"' EXIT

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || { echo "build first: mbx build" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$home" "$seed/skills/base-probe"
git clone -q --bare --single-branch --branch main "$root/ship" "$ship_remote"
git clone -q "$ship_remote" "$home/ship"
cp "$root/ship/config/config.toml" "$home/config.toml"
printf '' > "$work/providers.toml"

cat > "$seed/providers.toml" <<'TOML'
# The agents refresh selftest does not run a model.
TOML
cat > "$seed/skills/base-probe/SKILL.md" <<'SKILL'
---
name: base-probe
description: A community skill present before the server starts.
---
# Base probe
SKILL
cat > "$seed/skills/base-probe/__init__.py" <<'PY'
def base_probe():
    return "base"
PY
cat > "$seed/skills/base-probe/schema.json" <<'JSON'
{"functions":{"base_probe":{"type":"object","properties":{}}}}
JSON
git -C "$seed" init -q -b main
git -C "$seed" add .
git -C "$seed" -c user.name=selftest -c user.email=selftest@example.invalid commit -q -m base
git clone -q --bare --single-branch --branch main "$seed" "$remote"

port=$(free_port)
: > "$log"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  GONGGA_HOME="$(native "$home")" GONGGA_KEY="$key" GONGGA_SHIP_URL="$(native "$ship_remote")" \
  GONGGA_AGENTS_HOME="$(native "$private")" GONGGA_AGENTS_DIR="$(native "$community")" \
  GONGGA_AGENTS_URL="$(native "$remote")" GONGGA_PROVIDERS_CATALOG="$(native "$work/providers.toml")" \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
wait_ready "$port" || hard "the server never answered dial"
pid=$(child_pid)
owns_home "$pid" || hard "server.lock does not name this run's home"
for _ in $(seq 1 150); do grep -q 'community content' "$log" && break; sleep 0.2; done
grep -q 'community content' "$log" || hard "startup never finished the community sync"
[[ -f "$private/skills/base-probe/SKILL.md" ]] || hard "startup did not link the base skill"
[[ -f "$community/providers.toml" ]] || hard "startup did not clone the community checkout"

export GONGGA_SERVER="127.0.0.1:$port" GONGGA_HOME="$(native "$home")" GONGGA_KEY="$key"
client="$root/ship/skills/harness-python"
a_result=$(env GONGGA_SERVER="$GONGGA_SERVER" GONGGA_HOME="$GONGGA_HOME" GONGGA_KEY="$GONGGA_KEY" \
  "$root/scripts/uv-python.sh" - "$client" <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
import gongga
c = gongga.connect(); c.pump(0.3)
names = [row.get("name", "") for row in c.catalog]
print("UPDATE=%s" % ("update_agents" in names))
PY
)
echo "  client: $a_result"
[[ "$a_result" == *"UPDATE=True"* ]]
[[ -f "$private/skills/base-probe/SKILL.md" ]]
ok "A startup linked the community skill and published update_agents" $?
sleep 2
syncs=$(grep -c 'community content' "$log" 2>/dev/null || true)
[[ "$syncs" == 1 ]]
ok "A startup performed one sync and no second sync in the observation window (syncs=$syncs)" $?

mkdir -p "$seed/skills/agent-probe"
cat > "$seed/skills/agent-probe/SKILL.md" <<'SKILL'
---
name: agent-probe
description: A community skill added after the server starts.
---
# Agent probe
SKILL
cat > "$seed/skills/agent-probe/__init__.py" <<'PY'
def agent_probe():
    return "agent"
PY
cat > "$seed/skills/agent-probe/schema.json" <<'JSON'
{"functions":{"agent_probe":{"type":"object","properties":{}}}}
JSON
git -C "$seed" add .
git -C "$seed" -c user.name=selftest -c user.email=selftest@example.invalid commit -q -m agent-probe
git -C "$seed" push -q "$remote" main

c_result=$(env GONGGA_SERVER="$GONGGA_SERVER" GONGGA_HOME="$GONGGA_HOME" GONGGA_KEY="$GONGGA_KEY" \
  "$root/scripts/uv-python.sh" - "$client" <<'PY'
import sys, time
sys.path.insert(0, sys.argv[1])
import gongga
c = gongga.connect(); c.pump(0.3)
seen = False
end = time.monotonic() + 2
while time.monotonic() < end:
    for message in c.pump(0.3):
        event, _ = gongga._event(message)
        if event.get("t") == "commands":
            seen = True
print("COMMANDS=%s" % seen)
PY
)
echo "  client: $c_result"
[[ "$c_result" == *"COMMANDS=False"* ]]
[[ ! -e "$community/skills/agent-probe" && ! -e "$private/skills/agent-probe" ]]
ok "C an upstream commit alone changed neither the checkout nor the running catalog" $?

b_result=$(env GONGGA_SERVER="$GONGGA_SERVER" GONGGA_HOME="$GONGGA_HOME" GONGGA_KEY="$GONGGA_KEY" \
  "$root/scripts/uv-python.sh" - "$client" <<'PY'
import sys, time
sys.path.insert(0, sys.argv[1])
import gongga
c = gongga.connect(); c.pump(0.3)
reply = c.call("update_agents")
seen = False
end = time.monotonic() + 15
while not seen and time.monotonic() < end:
    for message in c.pump(0.3):
        event, _ = gongga._event(message)
        if event.get("t") == "commands":
            seen = True
print("OK=%s REPUBLISHED=%s" % (reply.ok, seen))
PY
)
echo "  update_agents: $b_result"
[[ "$b_result" == *"OK=True"* && "$b_result" == *"REPUBLISHED=True"* ]]
[[ -f "$community/skills/agent-probe/SKILL.md" && -f "$private/skills/agent-probe/SKILL.md" ]]
ok "B update_agents synced, linked and republished the new skill to a running client" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(($(date +%s) - started))
if [[ $fails == 0 ]]; then
  printf 'PASS · agents-refresh · %s · %ss\n' "$sha" "$elapsed"
else
  printf 'FAIL · agents-refresh · %s · %ss · %d\n' "$sha" "$elapsed" "$fails"
  exit 1
fi
