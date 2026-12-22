#!/usr/bin/env bash
# Providers are a startup snapshot until update_providers explicitly re-reads them.
#
#   A  editing providers.toml does not change a running client's roster
#   B  update_providers republishes Models and Commands to that client
#   C  changing keys.toml and refreshing retires the cached LLM client
#   D  an unchanged refresh keeps the generation and publishes nothing
#
# One server lifecycle, one temporary home, no real provider. `--keep` leaves it.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest/providers-refresh-update-providers"
home="$work/home"
agents="$work/agents"
remote="$work/ship-remote.git"
log="$work/server.log"
fake_log="$work/fake.log"
fake_pid_file="$work/fake.pid"
headers="$work/headers.jsonl"
key="providers-refresh-key"
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() { printf '  FAIL %s\n' "$1" >&2; [[ -f "$log" ]] && tail -30 "$log" >&2; exit 1; }
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
server_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
server_pids() {
  local locked parent win posix
  locked=$(server_pid)
  [[ -n "$locked" ]] || return 0
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  parent=$(powershell -NoProfile -Command \
    "\$p = Get-CimInstance Win32_Process -Filter 'ProcessId=$locked'; if (\$p) { \$p.ParentProcessId }" \
    2>/dev/null | tr -d '\r')
  if [[ -n "$parent" ]]; then
    powershell -NoProfile -Command \
      "\$p = Get-CimInstance Win32_Process -Filter 'ProcessId=$parent'; if (\$p -and (\$p.CommandLine -like '*--home *$posix*' -or \$p.CommandLine -like '*--home *$win*')) { \$p.ProcessId }" \
      2>/dev/null | tr -d '\r'
  fi
  printf '%s\n' "$locked"
}
free_port() { "$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'; }
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket();s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_tcp() { for _ in $(seq 1 300); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
wait_server() {
  for _ in $(seq 1 300); do
    env GONGGA_SERVER="127.0.0.1:$1" GONGGA_HOME="$home" GONGGA_KEY="$key" \
      "$root/scripts/uv-python.sh" - "$root" >/dev/null 2>&1 <<'PY'
import os, sys
sys.path.insert(0, os.path.join(sys.argv[1], "ship", "skills", "harness-python"))
import gongga
try:
    client = gongga.connect(timeout=0.5)
    client.close()
except Exception:
    sys.exit(1)
PY
    [[ $? == 0 ]] && return 0
    sleep 0.2
  done
  return 1
}
cleanup() {
  local pid
  for pid in $(server_pids) "$(tr -d '\r\n' < "$fake_pid_file" 2>/dev/null)"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  [[ "${1:-}" == keep ]] && { echo "note: kept $work"; return; }
  for _ in $(seq 1 10); do rm -rf "$work" 2>/dev/null; [[ ! -d "$work" ]] && break; sleep 0.5; done
  [[ -d "$work" ]] && echo "note: $work is still held" >&2
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

[[ -x "$bin/gongga-server.exe" ]] || { echo "build first: mbx build" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$home" "$agents"

# Both content repositories are local scratch clones: startup never reaches the
# main checkout, the live home, or the network.
git clone -q --bare --single-branch --branch main "$root/ship" "$remote"
git clone -q "$remote" "$home/ship"
git init -q --bare "$work/agents-remote.git"
# An existing non-repository is foreign to the harness and is never cloned over.
mkdir -p "$agents"
export GONGGA_AGENTS_DIR="$agents"
export GONGGA_AGENTS_HOME="$work/private-agents"
export GONGGA_AGENTS_URL="$work/agents-remote.git"
mkdir -p "$GONGGA_AGENTS_HOME"

port=$(free_port)
fake_port=$(free_port)
export FAKE_LLM_DUMP="$work/requests.jsonl"
export FAKE_LLM_HEADERS_DUMP="$headers"
: > "$FAKE_LLM_DUMP"
: > "$headers"
"$root/scripts/uv-python.sh" -c 'import os,runpy,sys;open(sys.argv[1],"w").write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name="__main__")' \
  "$fake_pid_file" "$root/scripts/fake_llm.py" "$fake_port" >"$fake_log" 2>&1 &
wait_tcp "$fake_port" || hard "the fake endpoint never listened"

cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "PROVIDERS_REFRESH_UNSET_KEY"
  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"
  [[provider.model]]
  id = "before"
  name = "Before"
  context = 100000
  modalities = ["text"]
  [provider.model.price]
  input = 0
  cache_read = 0
  output = 0
TOML
cat > "$GONGGA_AGENTS_HOME/keys.toml" <<'TOML'
[keys]
fake = "sk-old"
TOML
export GONGGA_PROVIDERS_CATALOG="$work/roster.toml"
export GONGGA_HOME="$home"
export GONGGA_KEY="$key"
export PATH="$home/bin:$bin:$PATH"
: > "$log"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION -u PROVIDERS_REFRESH_UNSET_KEY \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
wait_server "$port" || hard "the server never answered its UDP greeting"
[[ -s "$home/server.lock" ]] || hard "the server did not write server.lock"

status=0
env GONGGA_SERVER="127.0.0.1:$port" GONGGA_HOME="$home" GONGGA_KEY="$key" \
  "$root/scripts/uv-python.sh" - "$root" "$(native "$root")" "$work/roster.toml" "$GONGGA_AGENTS_HOME/keys.toml" <<'PY' || status=$?
import json
import os
import sys
import time

root, native_root, roster_path, keys_path = sys.argv[1:]
sys.path.insert(0, os.path.join(root, "ship", "skills", "harness-python"))
import gongga

client = gongga.connect()
client.pump(0.3)

def models():
    return {row["model"] for row in client.models}

def events_of(messages):
    for message in messages:
        yield gongga._event(message)[0]

def pump_for(seconds):
    end = time.time() + seconds
    events = []
    while time.time() < end:
        events.extend(gongga._event(message)[0] for message in client.pump(0.2))
    return events

def turn_done(session):
    end = time.time() + 30
    while time.time() < end:
        for message in client.pump(0.2):
            event, _ = gongga._event(message)
            if event.get("t") == "status" and event.get("session") == session:
                if event.get("outcome") in ("Done", "done"):
                    return True
    return False

initial = models()
assert "fake/before" in initial, initial
created = client.call(
    "new_session",
    id="providers-refresh",
    config={"model_config": {"model": "fake/before"}, "workspace": {"cwd": native_root}},
)
assert created.ok, created
started = client.call("send_message", session="providers-refresh", message="first")
assert started.ok, started
assert turn_done("providers-refresh"), "first turn did not finish"

with open(roster_path, "a", encoding="utf-8") as handle:
    handle.write('''
  [[provider.model]]
  id = "after"
  name = "After"
  context = 100000
  modalities = ["text"]
  [provider.model.price]
  input = 0
  cache_read = 0
  output = 0
''')
quiet = pump_for(3.0)
model_events = [event for event in quiet if event.get("t") == "models"]
assert "fake/after" not in models(), models()
assert not model_events, model_events
print("A_STALE=True EVENTS=0")

reply = client.call("update_providers")
assert reply.ok, reply
seen_models = any(
    event.get("t") == "models"
    and any(row.get("model") == "fake/after" for row in event.get("models", []))
    for event in events_of(reply.events)
)
seen_commands = any(event.get("t") == "commands" for event in events_of(reply.events))
end = time.time() + 10
while time.time() < end and not (seen_models and seen_commands):
    for event in events_of(client.pump(0.2)):
        if event.get("t") == "models":
            seen_models |= any(row.get("model") == "fake/after" for row in event.get("models", []))
        elif event.get("t") == "commands":
            seen_commands = True
assert seen_models and seen_commands, (seen_models, seen_commands)
assert "fake/after" in models(), models()
print("B_MODELS=True COMMANDS=True GENERATION=%s" % reply.message)

with open(keys_path, "w", encoding="utf-8") as handle:
    handle.write('[keys]\nfake = "sk-new"\n')
reply = client.call("update_providers")
assert reply.ok, reply
started = client.call("send_message", session="providers-refresh", message="second")
assert started.ok, started
assert turn_done("providers-refresh"), "second turn did not finish"
print("C_REFRESH=True")

reply = client.call("update_providers")
assert reply.ok, reply
assert "unchanged" in reply.message, reply.message
quiet = pump_for(2.0)
assert not [event for event in quiet if event.get("t") in ("models", "commands")], quiet
print("D_UNCHANGED=True EVENTS=0")
PY
echo "  client exit=$status"
ok "A/B/C/D explicit provider refresh scenarios" $status
"$root/scripts/uv-python.sh" - "$headers" <<'PY'
import json, sys
rows = [json.loads(line) for line in open(sys.argv[1], encoding="utf-8") if line.strip()]
auth = [next((value for key, value in row.items() if key.lower() == "authorization"), None) for row in rows]
assert auth == ["Bearer sk-old", "Bearer sk-new"], auth
print("C_KEYS=Bearer sk-old -> Bearer sk-new")
PY
ok "C a keys refresh retires the cached client" $?
[[ $status == 0 ]] || fails=$((fails + 1))

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · providers-refresh · %s\n' "$sha"; else printf 'FAIL · providers-refresh · %s (%d)\n' "$sha" "$fails"; exit 1; fi
