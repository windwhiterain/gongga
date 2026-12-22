#!/usr/bin/env bash
# Explicit config refresh on one real server and one connected client.
#
#   A  editing config.toml does not change the installed catalog
#   B  update_config installs the tool row and prompt snapshot, then publishes Commands
#   C  a tool schema change publishes Commands; a non-catalog change publishes nothing
#   D  an invalid edit is refused and the last good catalog keeps serving
#
# One server lifecycle, one temporary home, no LLM turn. `--keep` leaves the scene.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest/update-config-$(basename "$root")-$$"
home="$work/home"
log="$work/server.log"
remote="$work/ship-remote.git"
key=$("$root/scripts/uv-python.sh" -c 'import uuid; print(uuid.uuid4().hex)')
fails=0
server_pid=""
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() { printf '  FAIL %s\n' "$1" >&2; [[ -f "$log" ]] && tail -20 "$log" >&2; exit 1; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || hard "build first: mbx build"
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
owned_pid() {
  local pid="$1" win posix
  [[ -n "$pid" ]] || return 1
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(native "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter 'ProcessId=$pid' | Where-Object { \$_.CommandLine -like '*$win*' -or \$_.CommandLine -like '*$posix*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | grep -qx "$pid"
}
cleanup() {
  local pid
  for pid in "$server_pid"; do
    if owned_pid "$pid" && alive "$pid"; then taskkill //PID "$pid" //T //F >/dev/null 2>&1; fi
  done
  for _ in $(seq 1 50); do alive "$server_pid" || break; sleep 0.1; done
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$work" || echo "note: $work is still held; inspect server.lock pid $server_pid" >&2
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

mkdir -p "$home" || hard "cannot create $home"
git clone -q --bare --single-branch --branch main "$root/ship" "$remote" || hard "cannot create the local ship remote"
git clone -q "$remote" "$home/ship" || hard "cannot populate the temporary ship checkout"

port=$("$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
export GONGGA_HOME="$home"
export PATH="$home/bin:$bin:$PATH"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY \
  -u GONGGA_API_KEY_ENV -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION \
  GONGGA_KEY="$key" GONGGA_SHIP_URL="$(native "$remote")" \
  "$bin/gongga-server.exe" --home "$home" --config "$home/ship/config/config.toml" \
  --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &

# Readiness is the real client handshake, not a slept port probe.
"$root/scripts/uv-python.sh" - "$port" "$key" "$home" "$root" <<'PY'
import sys, time
sys.path.insert(0, sys.argv[4] + "/ship/skills/harness-python")
import gongga
end = time.time() + 30
while True:
    try:
        client = gongga.connect(port=int(sys.argv[1]), key=sys.argv[2], home=sys.argv[3], timeout=0.4)
        client.close()
        print("READY")
        break
    except (gongga.Unreachable, OSError):
        if time.time() >= end:
            raise SystemExit("server did not answer the handshake")
        time.sleep(0.1)
PY
ok "the server answered a real client handshake" $?
[[ -s "$home/server.lock" ]] || hard "server.lock was not written"
server_pid=$(tr -d '\r\n' < "$home/server.lock")
owned_pid "$server_pid" || hard "server.lock pid $server_pid does not serve $home"
printf '  pid=%s home=%s\n' "$server_pid" "$home"

# Let the harness's startup settle and its refresh door finish before editing.
for _ in $(seq 1 300); do
  grep -q "config refreshed" "$log" && break
  sleep 0.1
done
grep -q "config refreshed" "$log" || hard "the startup config refresh did not finish"

"$root/scripts/uv-python.sh" - "$port" "$key" "$home" "$root" "$log" <<'PY'
import os, re, sys, time
sys.path.insert(0, sys.argv[4] + "/ship/skills/harness-python")
import gongga
port, key, home, root, log = sys.argv[1:]
path = os.path.join(home, "ship", "config", "config.toml")
client = gongga.connect(port=int(port), key=key, home=home)
original = open(path, encoding="utf-8").read()
assert "[tool.config_probe]" not in original
failures = []

def check(name, condition, observation):
    print("  %s %s" % ("ok  " if condition else "FAIL", name))
    if not condition:
        failures.append(name)
    print("       %s" % observation)

def row():
    return next((r for r in client.catalog if r.get("name") == "config_probe"), None)

def argument():
    return next((a for a in (row() or {}).get("args", []) if a.get("name") == "probe"), None)

def tool_row(marker):
    return ('\n[tool.config_probe]\ncmd = "wait"\noffered = true\nsummary = "%s"\n'
            '[[tool.config_probe.parameters]]\nname = "probe"\nsentence = "%s"\n') % (marker, marker)

def command_events(messages):
    return [gongga._event(m)[0] for m in messages if gongga._event(m)[0].get("t") == "commands"]

def install_tool(marker):
    open(path, "w", encoding="utf-8", newline="").write(original + tool_row(marker))

install_tool("CONFIG_PROBE_V1")
messages = client.pump(0.5)
check("A edit alone does not refresh", row() is None and not command_events(messages),
      "catalog_has_probe=%s commands=%d" % (row() is not None, len(command_events(messages))))

prompt = re.sub(r"(?ms)^goal_notice = '''.*?'''", 'goal_notice = "CONFIG_REFRESH_PROMPT"', original, count=1)
assert prompt != original
install_tool("CONFIG_PROBE_V1")
open(path, "w", encoding="utf-8", newline="").write(prompt + tool_row("CONFIG_PROBE_V1"))
log_offset = os.path.getsize(log)
reply = client.call("update_config")
messages = reply.events + client.pump(0.2)
events = command_events(messages)
check("B update_config refreshes tools and prompts", reply.ok and row() is not None
      and argument().get("description") == "CONFIG_PROBE_V1" and len(events) == 1,
      "ok=%s read=%s catalog_changed=%s commands=%d" %
      (reply.ok, (reply.data or {}).get("read"), (reply.data or {}).get("catalog_changed"), len(events)))
with open(log, encoding="utf-8", errors="replace") as handle:
    handle.seek(log_offset)
    refresh_log = handle.read()
check("B prompt snapshot was replaced", "prompt templates refreshed" in refresh_log and "goal_notice" in refresh_log,
      "prompt_refresh_log=%s" % ("goal_notice" in refresh_log))

text = open(path, encoding="utf-8").read().replace("CONFIG_PROBE_V1", "CONFIG_PROBE_V2")
open(path, "w", encoding="utf-8", newline="").write(text)
reply = client.call("update_config")
events = command_events(reply.events + client.pump(0.2))
check("C schema change republishes Commands once", reply.ok and argument().get("description") == "CONFIG_PROBE_V2"
      and (reply.data or {}).get("catalog_changed") is True and len(events) == 1,
      "catalog_changed=%s commands=%d" % ((reply.data or {}).get("catalog_changed"), len(events)))

text, count = re.subn(r"(?m)^compress_above_tokens = .*$", "compress_above_tokens = 41000", open(path, encoding="utf-8").read(), count=1)
assert count == 1
open(path, "w", encoding="utf-8", newline="").write(text)
reply = client.call("update_config")
events = command_events(reply.events + client.pump(0.5))
check("C non-catalog change publishes nothing", reply.ok and (reply.data or {}).get("catalog_changed") is False
      and not events, "catalog_changed=%s commands=%d" % ((reply.data or {}).get("catalog_changed"), len(events)))

open(path, "a", encoding="utf-8").write("\n[invalid\n")
reply = client.call("update_config")
events = command_events(reply.events + client.pump(0.2))
check("D invalid edit preserves the last good catalog", not reply.ok and argument().get("description") == "CONFIG_PROBE_V2"
      and not events, "ok=%s commands=%d message=%s" % (reply.ok, len(events), reply.message))
client.close()
if failures:
    raise SystemExit("failed: " + ", ".join(failures))
print("SCENARIOS=A,B,C,D")
PY
ok "all config refresh scenarios" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · config-refresh · %s\n' "$sha"; else printf 'FAIL · config-refresh · %s (%d)\n' "$sha" "$fails"; exit 1; fi
