#!/usr/bin/env bash
# The session-owned PTC scratch skill, on real processes: the first ptc call seeds
# `<set root>/scratch` and an inbox message states its path (the Result does not);
# a script written there is importable in the running kernel; a changed dependency
# list is a new generation after del_channel; del_session removes the set root.
#
# One server lifecycle, N scenarios; one line of verdict at the end.
set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program -- the
# server is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${PTC_SELFTEST_BIN:-$root/target/debug}"
work="$root/.dev/selftest"
home="$work/ptc-scratch-home"
log="$work/ptc-scratch.log"
started=$SECONDS

fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
# A port nobody holds, asked for over TCP: a UDP answer names a different port space.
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
# Every process serving THIS home, whatever the run remembers. The home has several
# spellings, and matching one of them finds nothing.
serving_home() {
  local win; win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  local posix; posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

port=$(free_port)
server_pid=""
cleanup() {
  for pid in $(serving_home) "$server_pid"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

left=$(serving_home)
if [[ -n "${left// /}" ]]; then
  echo "a previous run left $(echo $left) serving $home; stopping it" >&2
  for pid in $left; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 2
fi
rm -rf "$home"; mkdir -p "$home"
cp -r "$root/ship" "$home/ship" 2>/dev/null
: > "$log"

# One model, never called: every scenario here is a command, not a turn. The roster
# exists so set_session's model check has something to agree with.
cat > "$work/ptc-scratch-roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
TOML
export GONGGA_PROVIDERS_CATALOG="$work/ptc-scratch-roster.toml"
export FAKE_API_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http_endpoint" ]] || { echo "the server published no HTTP endpoint" >&2; exit 1; }
wait_tcp "${http_endpoint##*:}" || { echo "the server never answered on $http_endpoint" >&2; exit 1; }
server_pid=$(child_pid)

# The scenarios: one python driver, the cli beside the home, the db as the witness.
"$root/scripts/uv-python.sh" - "$(native "$home")" "$(native "$root")" "$http_endpoint" <<'INNER'
import glob
import json
import os
import re
import sqlite3
import subprocess
import sys
import time

home, root, http = sys.argv[1:4]
cli = None
for name in ("gongga-cli.exe", "gongga-cli.cmd", "gongga-cli"):
    candidate = os.path.join(home, "bin", name)
    if os.path.isfile(candidate):
        cli = [candidate, "--home", home, "--server", http]
        break
assert cli, "the home's bin holds no gongga-cli"

fails = 0
def ok(label, condition):
    global fails
    print(f"  {'ok  ' if condition else 'FAIL'} {label}")
    if not condition:
        fails += 1

def call(name, **args):
    run = subprocess.run(cli + [json.dumps({"name": name, "args": args})],
                         capture_output=True, text=True)
    answer = None
    for line in run.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        obj = json.loads(line)
        event = obj.get("v", {}).get("event", {}) if obj.get("t") == "event" else obj
        if event.get("t") == "cmd_result":
            answer = event
    assert answer is not None, run.stdout
    result = answer.get("result")
    if isinstance(result, str):
        try:
            result = json.loads(result)
        except ValueError:
            pass
    return {"ok": answer.get("ok"), "result": result}

def body(result):
    # The first read window carries the driver's PTC_READY line before the JSON.
    return json.loads(result["output"].strip().splitlines()[-1])

def cell(code, cid="probe"):
    answer = call("run_code", code=code, session="scratch", id=cid, wait=8000)
    assert answer.get("ok"), answer
    result = answer["result"]
    deadline = time.time() + 300
    while not result.get("matched") and result.get("exit") is None and time.time() < deadline:
        answer = call("exec", id=result["id"], session="scratch", wait=3000)
        assert answer.get("ok"), answer
        result = answer["result"]
    assert result.get("matched"), f"the cell never answered: {result}"
    return result

created = call("set_session", id="scratch", config={
    "model_config": {"model": "fake/flash-fake"},
    "workspace": {"cwd": root},
})
ok("a session is created", created.get("ok") is True)

first = cell("1+1")
answer_body = body(first)
ok("the first cell answers", answer_body.get("error") is None and answer_body.get("result") == "2")
ok("the Result does not carry the scratch notice", "scratch skill is at" not in first["output"])

def strings(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for part in value.values():
            yield from strings(part)
    elif isinstance(value, list):
        for part in value:
            yield from strings(part)

with sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True) as db:
    rows = db.execute(
        "select display from messages where display like '%scratch skill is at%'").fetchall()
ok("the inbox carries the scratch notice", len(rows) == 1)
notice = ""
for (display,) in rows:
    try:
        parsed = json.loads(display)
    except ValueError:
        parsed = display
    for text in strings(parsed):
        if "scratch skill is at" in text:
            notice = text
stated = re.search(r"scratch skill is at (.*?)\. Write", notice)
ok("the notice states a path", stated is not None)
scratch = stated.group(1) if stated else ""
ok("the path is under the home's skill-set", scratch.replace("\\", "/").startswith(
    home.replace("\\", "/") + "/skill-set/"))
ok("the seed is a package project", os.path.isfile(os.path.join(scratch, "__init__.py"))
   and os.path.isfile(os.path.join(scratch, "pyproject.toml")))

with open(os.path.join(scratch, "marker.py"), "w", encoding="utf-8") as f:
    f.write('VALUE = "SCRATCH_LIVE"\n')
live = cell("from scratch.marker import VALUE; print(VALUE)")
ok("a script written later is importable in the running kernel",
   "SCRATCH_LIVE" in body(live).get("stdout", ""))

with open(os.path.join(home, ".ptc-environment"), encoding="utf-8") as f:
    before = f.read().strip()
project = os.path.join(scratch, "pyproject.toml")
with open(project, encoding="utf-8") as f:
    text = f.read()
with open(project, "w", encoding="utf-8") as f:
    f.write(text.replace("dependencies = []", 'dependencies = ["six"]'))
ended = call("del_channel", path=first["id"], session="scratch")
ok("the ptc channel is deleted", ended.get("ok") is True)
dep = cell("import six; print('SIX_OK', six.__version__)")
ok("the new dependency imports after a kernel restart",
   "SIX_OK" in body(dep).get("stdout", ""))
with open(os.path.join(home, ".ptc-environment"), encoding="utf-8") as f:
    after = f.read().strip()
ok("the dependency change selected a new generation", before != after)

with sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True) as db:
    again = db.execute(
        "select count(*) from messages where display like '%scratch skill is at%'").fetchone()[0]
ok("a restarted kernel is not notified again", again == 1)

deleted = call("del_session", path="scratch")
ok("the session is deleted", deleted.get("ok") is True)
ok("the set root went with the session", not os.path.exists(scratch)
   and not glob.glob(os.path.join(home, "skill-set", "*", "scratch")))

sys.exit(1 if fails else 0)
INNER
scenarios=$?
ok "the scenario table" "$scenarios"

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$((SECONDS - started))
if [[ "$fails" == 0 ]]; then
  printf 'PASS · %ss · build %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · %ss · build %s\n' "$elapsed" "$sha"
  exit 1
fi
