#!/usr/bin/env bash
# A remote skill runs on the machine its package path names, through the peer
# runner, with the shared Python runtime placed there and uv found there.
#
# One line of verdict at the end; `-v` keeps narration visible.
set -uo pipefail
started=$(date +%s)
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${REMOTE_SKILL_SELFTEST_BIN:-$root/target/debug}"
work="$root/.dev/remoteskill"
home="$work/home"
peer_home="$work/peer"
project="$peer_home/project"
log="$work/server.log"
verbose=${1:-}
fails=0
say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || { echo "build first: mbx build" >&2; exit 1; }
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(native "$home")
  powershell -NoProfile -Command "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" 2>/dev/null | tr -d '\r' | tr '\n' ' '
}
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket();s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_http() { for _ in $(seq 1 300); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
port_of() { printf '%s' "${1##*:}"; }

cleanup() {
  local pids pid
  pids=$(serving_home)
  for pid in $pids; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 1
  rm -rf "$peer_home" "$home" 2>/dev/null || true
}
trap cleanup EXIT

# A previous interrupted run must not leave its server holding this home.
left=$(serving_home)
for pid in $left; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
[[ -n "${left// /}" ]] && sleep 2
rm -rf "$work"; mkdir -p "$home" "$peer_home" "$project/.agents/skills/peer-probe" "$project/.agents/skills/peer-body" "$work/agents"
: > "$log"

# The peer home is this run's own: both the runner greeting and every placed byte
# must stay there. The Direct endpoint makes the same machine the peer for this test.
peer_project=$(native "$project")
peer_home_native=$(native "$peer_home")
runner="$bin/gongga-runner.exe"
[[ -x "$runner" ]] || runner="$bin/gongga-runner"

cat > "$project/.agents/skills/peer-probe/SKILL.md" <<'MD'
---
name: peer-probe
description: a project skill that answers where it ran
---
# peer-probe
MD
cat > "$project/.agents/skills/peer-probe/schema.json" <<'JSON'
{"functions": {
  "probe": {"type": "object", "properties": {"text": {"type": "string", "x-type": "str"}}},
  "typed": {"type": "object", "properties": {"text": {"type": "string", "x-type": "str"}}, "required": ["text"]},
  "aping": {"type": "object", "properties": {"text": {"type": "string", "x-type": "str"}}, "async": true},
  "code": {"type": "object", "properties": {}},
  "call_server": {"type": "object", "properties": {"text": {"type": "string", "x-type": "str"}}},
  "cli_call": {"type": "object", "properties": {"text": {"type": "string", "x-type": "str"}}}
}}
JSON
cat > "$project/.agents/skills/peer-probe/__init__.py" <<'PY'
import os
import platform
import sys


def probe(text: str = "") -> str:
    import gongga

    return (
        "probe:"
        + text
        + "|cwd="
        + os.getcwd().replace("\\", "/")
        + "|remote="
        + os.environ.get("GONGGA_REMOTE", "")
        + "|home="
        + os.environ.get("GONGGA_HOME", "")
        + "|http="
        + os.environ.get("GONGGA_HTTP", "")
        + "|cli="
        + os.environ.get("GONGGA_CLI", "")
        + "|skill="
        + os.environ.get("GONGGA_SKILL", "")
        + "|gongga="
        + gongga.__file__.replace("\\", "/")
        + "|node="
        + platform.node()
    )


def typed(text: str = "") -> str:
    return "typed:" + type(text).__name__ + ":" + str(text)


async def aping(text: str = "") -> str:
    return "aping:" + text


def code() -> int:
    return 7


def call_server(text: str = "") -> str:
    import gongga

    with gongga.connect() as server:
        reply = server.call("ls_skill", path="peer-probe", session="peer")
        return "callsrv:" + text + ":" + str(reply.ok) + ":" + str("peer-probe" in reply.message)


def cli_call(text: str = "") -> str:
    import subprocess

    command = '{"name":"ls_skill","args":{"path":"peer-probe","session":"peer"}}'
    script = "exec \"$1\" '" + command + "'"
    done = subprocess.run(
        ["bash", "-c", script, "gongga-cli", os.environ.get("GONGGA_CLI", "")],
        capture_output=True,
        text=True,
    )
    return (
        "cli:"
        + text
        + ":"
        + str(done.returncode)
        + ":"
        + str("peer-probe" in (done.stdout + done.stderr))
    )
PY
cat > "$project/.agents/skills/peer-body/SKILL.md" <<'MD'
---
name: peer-body
description: prose only, which a remote call refuses
---
# peer-body
MD

cat > "$work/remotes.toml" <<TOML
[remotes.directpeer]
runner = "$(native "$runner")"
TOML

# Content and a roster this server can start with; no model request is made.
git clone --quiet --shared "$root/ship" "$home/ship" || { echo "could not clone content" >&2; exit 1; }
dead_port=$(free_port)
cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$dead_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
TOML

port=$(free_port)
key=remote-skill-selftest-key
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI \
  -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_HTTP -u GONGGA_HTTP_BIND \
  USERPROFILE="$peer_home_native" \
  GONGGA_SHIP_URL="$root/ship" \
  GONGGA_AGENTS_HOME="$work/agents" \
  GONGGA_AGENTS_DIR="$work/agents/community" \
  GONGGA_REMOTES_CATALOG="$work/remotes.toml" \
  GONGGA_PROVIDERS_CATALOG="$work/roster.toml" \
  FAKE_API_KEY=sk-fake \
  GONGGA_KEY="$key" \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
if [[ -z "$http_endpoint" ]]; then echo "the server published no HTTP endpoint" >&2; sed -n '1,30p' "$log" >&2; exit 1; fi
wait_http "$(port_of "$http_endpoint")" || { echo "the server never answered on $http_endpoint" >&2; sed -n '1,30p' "$log" >&2; exit 1; }
say "server log: $log"

cli=("$root/scripts/uv-python.sh" "$home/ship/skills/gongga/gongga_cli.py" --home "$home" --server "$http_endpoint" --key "$key")
# Pull the command-result message out of the CLI envelope; stdout stays the answer.
result() {
  "$root/scripts/uv-python.sh" -c 'import json,sys
for line in sys.stdin:
    try: v=json.loads(line)
    except Exception: continue
    e=v.get("v",{}).get("event",{})
    if e.get("t")=="cmd_result":
        print(e.get("message",""))
        print("OK", e.get("ok"))
        break' | tr -d '\r'
}

session="$("$root/scripts/uv-python.sh" -c 'import json,sys
print(json.dumps({"name":"new_session","args":{"id":"peer","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"remote://directpeer/"+sys.argv[1]}}}}))' "$peer_project")"
created=$("${cli[@]}" "$session" 2>&1)
say "$created"
[[ "$created" == *'"ok":true'* ]]; ok "a session stands on directpeer at its project" $?

lsout=$("${cli[@]}" '{"name":"ls_skill","args":{"session":"peer","path":"peer-probe"}}' 2>&1)
[[ "$lsout" == *"peer-probe"* ]]; ok "ls_skill lists the peer project skill" $?

# A schema is read from the peer, and its async mark refuses a call on any machine:
# a peer skill has no channel whose wait could hold an async call.
out=$("${cli[@]}" '{"name":"probe","skill":"peer-probe","args":{"session":"peer","text":"hello"}}' 2>&1)
say "$out"
ans=$(printf '%s\n' "$out" | result)
printf '%s\n' "$ans" > "$work/probe.txt"
grep -q '^probe:hello' "$work/probe.txt"; p1=$?
grep -q "cwd=$peer_project" "$work/probe.txt"; p2=$?
grep -q '|remote=|home=' "$work/probe.txt" && grep -q '|http=127.0.0.1:' "$work/probe.txt"; p3=$?
grep -q '|skill=peer-probe|' "$work/probe.txt"; p4=$?
grep -q "|gongga=.*/.gongga/skill-set/" "$work/probe.txt"; p5=$?
grep -q '|cli=.*/.gongga/bin/gongga-cli' "$work/probe.txt"; p9=$?
ok "the peer's function runs there with its project cwd" $((p1 || p2))
ok "the peer has only its loopback HTTP door, not this server's home or remote vars" $p3
ok "the peer receives GONGGA_SKILL and the placed gongga runtime" $((p4 || p5))
ok "the peer is given GONGGA_CLI at the device root's bin" $p9
grep -q "$peer_home_native/.gongga/skill-set/" "$work/probe.txt"; p6=$?
ok "the skill set was placed under the peer home" $p6
ls "$peer_home"/.gongga/skill-set/*/gongga/gongga_skill.py >/dev/null 2>&1; p7=$?
ok "the peer skill set holds the gongga runtime" $p7
ls "$peer_home"/.gongga/skill-set/*/.gongga-skill-set.json >/dev/null 2>&1; p8=$?
ok "the peer skill set has its manifest" $p8

callsrv=$("${cli[@]}" '{"name":"call_server","skill":"peer-probe","args":{"session":"peer","text":"hi"}}' 2>&1)
say "$callsrv"
[[ "$callsrv" == *'"ok":true'* && "$callsrv" == *'callsrv:hi:True:True'* ]]
ok "a peer skill sends a command back through the runner's HTTP door" $?

cliout=$("${cli[@]}" '{"name":"cli_call","skill":"peer-probe","args":{"session":"peer","text":"hi"}}' 2>&1)
say "$cliout"
[[ "$cliout" == *'"ok":true'* && "$cliout" == *'cli:hi:0:True'* ]]
ok "a peer skill runs its GONGGA_CLI shim to the command layer" $?

typed=$("${cli[@]}" '{"name":"typed","skill":"peer-probe","args":{"session":"peer","text":7}}' 2>&1)
[[ "$typed" == *"typed:str:7"* && "$typed" == *'"ok":true'* ]]; ok "the peer's schema types its arguments" $?

aping=$("${cli[@]}" '{"name":"aping","skill":"peer-probe","args":{"session":"peer","text":"ok"}}' 2>&1)
say "$aping"
[[ "$aping" == *"aping is async"* && "$aping" == *"no channel"* && "$aping" == *'"ok":false'* && "$aping" != *"aping:ok"* ]]
ok "a remote async function is refused like a local one" $?

codeout=$("${cli[@]}" '{"name":"code","skill":"peer-probe","args":{"session":"peer"}}' 2>&1)
[[ "$codeout" == *"[exit status 7]"* ]]; ok "the peer skill's exit status is the call's" $?

bodyout=$("${cli[@]}" '{"name":"anything","skill":"peer-body","args":{"session":"peer"}}' 2>&1)
[[ "$bodyout" == *"only as a Python call"* && "$bodyout" == *"__init__.py"* && "$bodyout" == *"remote://directpeer/"* ]]; ok "a peer body skill is refused with its peer path" $?

elapsed=$(( $(date +%s) - started ))
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then
  printf 'PASS · remote-skill · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · remote-skill · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"
  exit 1
fi
