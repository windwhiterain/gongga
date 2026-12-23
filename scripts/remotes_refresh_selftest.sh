#!/usr/bin/env bash
# Explicit remotes refresh on one real server: an edit is invisible until the cmd,
# the cmd publishes the new completion names, and an unknown name never falls back.
#
#   A  editing remotes.toml after startup does not change name resolution
#   B  update_remotes makes the new name resolvable and publishes one remotes event
#   C  an unconfigured name is still refused, never treated as this machine
#   D  a second unchanged refresh publishes no remotes event
#
# One server lifecycle, one temporary home, no LLM turn. The server key is explicit.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
tag="update-remotes-$(basename "$root")-$$"
work="$root/.dev/selftest/$tag"
home="$work/home"
content="$work/content.git"
log="$work/server.log"
pid_file="$work/server.pid"
wrapper_pid_file="$work/wrapper.pid"
remotes="$work/remotes.toml"
server_pid=""
cleanup_pid=""
cleanup() {
  if [[ -z "$cleanup_pid" && -s "$wrapper_pid_file" ]]; then
    cleanup_pid=$(tr -d '\r\n' < "$wrapper_pid_file")
  fi
  if [[ -z "$cleanup_pid" && -s "$pid_file" ]]; then
    cleanup_pid=$(tr -d '\r\n' < "$pid_file")
  fi
  if [[ -z "$cleanup_pid" && -s "$home/server.lock" ]]; then
    cleanup_pid=$(tr -d '\r\n' < "$home/server.lock")
  fi
  if [[ -n "$cleanup_pid" ]] && tasklist //FI "PID eq $cleanup_pid" //NH 2>/dev/null | grep -q "$cleanup_pid"; then
    taskkill //PID "$cleanup_pid" //T //F >/dev/null 2>&1
    for _ in $(seq 1 50); do
      tasklist //FI "PID eq $cleanup_pid" //NH 2>/dev/null | grep -q "$cleanup_pid" || break
      sleep 0.1
    done
  fi
  if [[ -n "$cleanup_pid" ]] && tasklist //FI "PID eq $cleanup_pid" //NH 2>/dev/null | grep -q "$cleanup_pid"; then
    echo "note: selftest supervisor $cleanup_pid is still alive; kept $work" >&2
    return
  fi
  rm -rf "$work"
}
trap cleanup EXIT

[[ -x "$bin/gongga-server.exe" ]] || { echo "build first: mbx build" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$home" "$work/agents"
git clone -q --bare --single-branch --branch main "$root/ship" "$content"
git clone -q "$content" "$home/ship"
cp "$root/ship/config/config.toml" "$home/config.toml"
sed -i \
  -e 's/^# model_name = ""/model_name = "flash-fake"/' \
  -e 's/^# provider = "deepseek-official"/provider = "fake"/' \
  -e 's|^# base_url = ""|base_url = "http://127.0.0.1:9/v1"|' \
  "$home/config.toml"
cat > "$work/providers.toml" <<'TOML'
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:9/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
: > "$remotes"

port=$("$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
export GONGGA_HOME="$home"
export GONGGA_SERVER="127.0.0.1:$port"
export GONGGA_KEY="update-remotes-selftest-key"
export GONGGA_SHIP_URL="$content"
export GONGGA_PROVIDERS_CATALOG="$work/providers.toml"
export GONGGA_AGENTS_HOME="$work/agents"
export GONGGA_REMOTES_CATALOG="$(native "$remotes")"
export FAKE_API_KEY=sk-fake
export PATH="$home/bin:$bin:$PATH"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_SUPERVISED -u GONGGA_SUPERVISOR -u GONGGA_LAST_EXIT \
  "$root/scripts/uv-python.sh" - "$bin/gongga-server.exe" "$home" "$port" "$wrapper_pid_file" >>"$log" 2>&1 <<'PY' &
import os
import subprocess
import sys

program, home, port, pid_file = sys.argv[1:]
with open(pid_file, "w", encoding="utf-8") as handle:
    handle.write(str(os.getpid()))
env = os.environ.copy()
env["GONGGA_SUPERVISED"] = "1"
env["GONGGA_SUPERVISOR"] = str(os.getpid())
child = subprocess.Popen(
    [program, "--home", home, "--bind", "127.0.0.1:" + port, "--log", "info"],
    env=env,
)
sys.exit(child.wait())
PY

"$root/scripts/uv-python.sh" - "$root" "$remotes" "$pid_file" <<'PY'
import os
import sys
import time

root, remotes, pid_file = sys.argv[1:]
sys.path.insert(0, os.path.join(root, "ship", "skills", "harness-python"))
import gongga

client = None
for _ in range(200):
    try:
        client = gongga.connect(timeout=0.25)
        break
    except gongga.Unreachable:
        time.sleep(0.05)
if client is None:
    raise SystemExit("the server never answered a dial")
with open(pid_file, "w", encoding="utf-8") as handle:
    handle.write(str(client.pid))

try:
    def remote_events(messages):
        return [
            event["remotes"]
            for message in messages
            for event, _ in [gongga._event(message)]
            if event.get("t") == "remotes"
        ]

    with open(remotes, "w", encoding="utf-8") as handle:
        handle.write('[remotes.fresh]\nrunner = "cmd.exe /c exit 1"\n')

    before = client.call("list_paths", path="remote://fresh//tmp")
    assert not before.ok and "no remote named" in before.message, before.message
    print("A=refused-before-update")

    refreshed = client.call("update_remotes")
    assert refreshed.ok, refreshed.message
    assert remote_events(refreshed.events + client.pump(0.3)) == [["fresh"]], refreshed.events
    resolved = client.call("list_paths", path="remote://fresh//tmp")
    assert not resolved.ok and "no remote named" not in resolved.message, resolved.message
    print("B=resolved-and-published")

    unknown = client.call("list_paths", path="remote://missing//tmp")
    assert not unknown.ok and "no remote named" in unknown.message, unknown.message
    local = client.call("list_paths", path="")
    assert local.ok, local.message
    print("C=unknown-refused-local-ok")

    unchanged = client.call("update_remotes")
    assert unchanged.ok, unchanged.message
    assert remote_events(unchanged.events + client.pump(0.3)) == [], unchanged.events
    print("D=unchanged-silent")
    print("SCENARIOS=PASS")
finally:
    client.close()
PY
status=$?
[[ -s "$pid_file" ]] && server_pid=$(tr -d '\r\n' < "$pid_file")
[[ -s "$wrapper_pid_file" ]] && cleanup_pid=$(tr -d '\r\n' < "$wrapper_pid_file")
if [[ $status != 0 ]]; then
  echo "FAIL · remotes-refresh · dial/scenario exit=$status" >&2
  tail -30 "$log" >&2 || true
  exit "$status"
fi
[[ -n "$server_pid" ]] || { echo "FAIL · remotes-refresh · no greeting pid" >&2; exit 1; }
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
printf 'PASS · remotes-refresh · %s · pid=%s · supervisor=%s\n' "$sha" "$server_pid" "$cleanup_pid"
