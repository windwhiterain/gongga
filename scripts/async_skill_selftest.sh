#!/usr/bin/env bash
# The async skill contract at L3: a command refuses an `async def` function and names
# `exec`'s `gongga_cli` door, that door runs the function in the CLI process, a sync
# function still travels to the server, and a real turn's exec channel holds the wait
# and reads the answer back. A sync skill's string answer is also checked as the
# XML envelope the provider receives. One server lifecycle, one
# scratch content repository copied from the checkout under test, and a project skill of
# this run's own.
#
# `GONGGA_SHIP_CONTENT` names a content checkout to copy the Python surface from; it
# defaults to this checkout's `ship`, which a linked worktree does not have.
# One line of verdict at the end; `-v` keeps the home and the log.
# See `docs/notes/server-tools-skill.md`, "Async functions".
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
wait_tcp() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { [[ -f "$home/server.lock" ]] && tr -d '\r\n' < "$home/server.lock"; }
dial_ready() {
  # The harness speaks UDP: readiness is a hello and one harmless command, not a
  # TCP port probe. The first hello also builds the greeting's catalog once.
  [[ -s "$home/server.http" ]] || return 1
  local endpoint
  endpoint=$(tr -d '\r\n' < "$home/server.http")
  GONGGA_HTTP="$endpoint" GONGGA_HOME="$home" "$root/scripts/uv-python.sh" -c 'import sys
sys.path.insert(0, sys.argv[1])
import gongga
c = gongga.connect(timeout=1.0)
c.call("ls_session")
c.close()' "$home/ship/python" >/dev/null 2>&1
}

verbose="${1:-}"
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
base=$(basename "$root")
started=$(date +%s)
work="$root/.dev/async-skill-$base-$$"
home="$work/home"
checkout="$work/checkout"
log="$home/server.log"
dump="$work/requests.jsonl"
content="$work/content"
from="${GONGGA_SHIP_CONTENT:-$root/ship}"
fails=0
say() { printf '%s\n' "$*"; }
ok() {
  if [[ "$2" == 0 ]]; then say "  ok   $1"; else say "  FAIL $1"; fails=$((fails + 1)); fi
}

[[ -f "$from/config/config.toml" ]] || {
  echo "no content checkout to copy: set GONGGA_SHIP_CONTENT (tried $from)" >&2
  exit 2
}
protocol=$(awk -F' = ' '$1 == "protocol" { print $2 }' "$root/crates/server/ship.toml" | sed 's/[[:space:]]*$//')
[[ -n "$protocol" ]] || { echo "no protocol in $root/crates/server/ship.toml" >&2; exit 2; }

fake_pid=""
turns=0
# Only the pid this run wrote down is a candidate, and only after its command line
# names this run's home. A live home is never selected by image name or by a broad
# process-tree match.
cleanup() {
  local pid marker win posix
  pid=$(child_pid)
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  if [[ -n "$pid" ]]; then
    powershell -NoProfile -Command "\$p = Get-CimInstance Win32_Process -Filter 'ProcessId=$pid' -ErrorAction SilentlyContinue; if (\$p -and \$p.CommandLine -and (\$p.CommandLine -like '*--home *$win*' -or \$p.CommandLine -like '*--home *$posix*')) { \$parent = Get-CimInstance Win32_Process -Filter ('ProcessId=' + \$p.ParentProcessId) -ErrorAction SilentlyContinue; if (\$parent -and \$parent.CommandLine -and (\$parent.CommandLine -like '*--home *$win*' -or \$parent.CommandLine -like '*--home *$posix*')) { taskkill /PID \$parent.ProcessId /T /F 2>\$null } else { taskkill /PID \$p.ProcessId /T /F 2>\$null } }" >/dev/null 2>&1
  fi
  if [[ -n "$fake_pid" ]]; then
    marker=$(basename "$work")
    powershell -NoProfile -Command "\$p = Get-CimInstance Win32_Process -Filter 'ProcessId=$fake_pid' -ErrorAction SilentlyContinue; if (\$p -and \$p.CommandLine -like '*$marker*') { taskkill /PID $fake_pid /T /F 2>\$null }" >/dev/null 2>&1
  fi
  sleep 1
  if [[ "$verbose" == "-v" ]]; then
    say "kept: $work"
    return 0
  fi
  rm -rf "$work" 2>/dev/null || { sleep 3; rm -rf "$work" 2>/dev/null; } ||
    echo "note: $work is still held by a process" >&2
}
trap cleanup EXIT

rm -rf "$work"
mkdir -p "$home" "$content/python" "$content/config" "$content/skills" "$work"
: > "$log"
: > "$dump"

# The content under test is the working tree's bytes, committed into this run's own
# repository so the home can install them. A clone of a checkout would carry only
# committed state, which is not what an edit being checked is.
cp "$from"/skills/gongga/*.py "$content/python/"
cp "$from"/skills/gongga/pyproject.toml "$content/python/"
cp "$from"/skills/gongga/uv.lock "$content/python/" 2>/dev/null || true
mkdir -p "$content/ptc"
cp "$from"/skills/ptc/*.py "$content/ptc/"
cp "$from"/skills/ptc/pyproject.toml "$content/ptc/"
cp "$from"/skills/ptc/uv.lock "$content/ptc/" 2>/dev/null || true
cp "$from/config/config.toml" "$content/config/config.toml"
mkdir -p "$content/skills/placeholder"
cat > "$content/skills/placeholder/SKILL.md" <<'MD'
---
name: placeholder
description: keeps the scratch content's harness skill root non-empty
---

# placeholder

This body is not called; it is the root the install refuses to do without.
MD
cat > "$content/ship.toml" <<TOML
protocol = $protocol

config = "config/config.toml"

python = "python"
ptc = "ptc"

[skills]
harness = "skills"
TOML
git -C "$content" init -q
git -C "$content" branch -m main
git -C "$content" config user.email selftest@example.invalid
git -C "$content" config user.name selftest
git -C "$content" add -A
git -C "$content" commit -qm "async skill selftest content"

# The function under test is in the project bucket: the resolver has to take the
# session's checkout, which is why the CLI asks ls_skill instead of walking again.
mkdir -p "$checkout/.agents/skills/asink"
cat > "$checkout/.agents/skills/asink/SKILL.md" <<'MD'
---
name: asink
description: an async function and a sync one, for the channel contract
---

# asink

`slow(text, seconds)` awaits and prints its answer. `quick(text)` answers at once.
MD
cat > "$checkout/.agents/skills/asink/__init__.py" <<'PY'
import asyncio


async def slow(text: str = "", seconds: float = 0):
    """Await, then print the answer.

    Args:
        text: the word the answer carries.
        seconds: how long to wait before answering.
    """
    await asyncio.sleep(seconds)
    print(f"ASYNC_ANSWER:{text}", flush=True)
    return 0


def quick(text: str = ""):
    """Answer at once.

    Args:
        text: the word the answer carries.
    """
    return f"SYNC_ANSWER:{text}"
PY
# The same generator writes this skill's schema, so the selftest also proves that a
# schemaless function still gets the top-level `/message` projection from the server.
"$root/scripts/uv-python.sh" "$content/python/schemas.py" "$checkout/.agents/skills" || {
  echo "could not write the test skill's schema" >&2
  exit 2
}

port=$(free_port)
fake_port=$(free_port)
cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "ASYNC_SKILL_SELFTEST_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$work/roster.toml"
export ASYNC_SKILL_SELFTEST_KEY=sk-fake
export GONGGA_HOME="$home"
export GONGGA_SHIP_URL="$content"

fake_up() {
  if [[ -n "$fake_pid" ]]; then
    alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
    for _ in $(seq 1 50); do
      "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(1 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 0)' "$fake_port" && break
      sleep 0.2
    done
  fi
  rm -f "$work/fake.pid"
  env FAKE_LLM_TOOL="$1" FAKE_LLM_TOOL_ARGS="$2" FAKE_LLM_DUMP="$dump" \
    "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
    "$work/fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/fake.log" 2>&1 &
  for _ in $(seq 1 50); do [[ -s "$work/fake.pid" ]] && break; sleep 0.2; done
  fake_pid=$(cat "$work/fake.pid" 2>/dev/null)
  wait_tcp "$fake_port"
}

wait_turn() {
  turns=$((turns + 1))
  local key="turn end session=$1"
  for _ in $(seq 1 240); do
    [[ "$(grep -c "$key" "$log" 2>/dev/null)" -ge "$turns" ]] && return 0
    sleep 0.5
  done
  return 1
}

channel_result() {
  "$root/scripts/uv-python.sh" - "$home" <<'INNER'
import json
import sqlite3
import sys

c = sqlite3.connect(f"file:{sys.argv[1]}/gongga.db?mode=ro", uri=True)
sid = c.execute("select id from sessions where name='reader'").fetchone()
if sid is None:
    raise SystemExit("no reader session")
row = c.execute(
    "select display from messages where session_id=? and kind='tool_result' "
    "order by [index] desc limit 1", (sid[0],)
).fetchone()
try:
    outer = json.loads(row[0]) if row else {}
except (TypeError, ValueError):
    outer = {"output": row[0] if row else ""}
output = outer.get("output", "")
if isinstance(output, str):
    try:
        result = json.loads(output)
    except (TypeError, ValueError):
        result = outer
else:
    result = output
print(result.get("output", ""))
print("exit=" + str(result.get("exit")))
INNER
}

last_projected_tool() {
  "$root/scripts/uv-python.sh" - "$home" "$1" <<'INNER'
import json, sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}/gongga.db?mode=ro", uri=True)
row = c.execute("select id from sessions where name=?", (sys.argv[2],)).fetchone()
if row is None:
    print("")
    raise SystemExit
for (content,) in c.execute(
    "select content from messages where session_id=? and kind='tool_result' order by [index] desc limit 1",
    (row[0],),
):
    try:
        item = json.loads(content or "{}")
    except ValueError:
        item = {}
    print(item.get("output", "") if isinstance(item, dict) else "")
INNER
}

fake_up "" "{}" || { echo "the stand-in never answered on 127.0.0.1:$fake_port" >&2; exit 1; }
server_bin="$bin/gongga-server.exe"
[[ -x "$server_bin" ]] || server_bin="$bin/gongga-server"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do
  pid=$(child_pid)
  [[ -n "$pid" ]] && ! alive "$pid" && break
  if dial_ready "$port"; then break; fi
  sleep 0.1
done
if ! dial_ready "$port"; then
  echo "the server never answered on 127.0.0.1:$port; its log says:" >&2
  sed -n '1,30p' "$log" >&2
  exit 1
fi
export GONGGA_HTTP="$(tr -d '\r\n' < "$home/server.http")"
cli=("$home/bin/gongga-cli" --home "$home" --server "$GONGGA_HTTP" --key "$(tr -d '\r\n' < "$home/server.key")")

created=$("${cli[@]}" '{"name":"set_session","args":{"id":"reader","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$checkout")"'"}}}}' 2>&1)
say "$created"
[[ "$created" == *'"ok":true'* ]]
ok "a session stands in the checkout holding the async skill" $?

# The command layer answers now, and its refusal is the door a caller must take.
out=$(GONGGA_SESSION=reader GONGGA_HOME="$home" GONGGA_HTTP="$(tr -d '\r\n' < "$home/server.http")" \
  "$root/scripts/uv-python.sh" -c 'import sys
sys.path.insert(0, sys.argv[1])
import gongga
c = gongga.connect()
r = c.call("slow", skill="asink", text="refused", seconds=0)
print("ok=" + str(r.ok))
print(r)
c.close()' "$home/ship/python" 2>&1)
say "$out"
[[ "$out" == *"ok=False"* && "$out" == *"asink.slow is async"* && "$out" == *'bin="gongga_cli"'* ]]
ok "the command layer refuses an async function and names the exec door" $?

# The CLI the channel runs answers in its own process, and no slow command ran.
out=$(GONGGA_SESSION=reader "${cli[@]}" '{"name":"slow","skill":"asink","args":{"text":"via-shim","seconds":0.2}}' 2>&1)
code=$?
say "$out"
[[ $code == 0 && "$out" == *"ASYNC_ANSWER:via-shim"* && "$out" != *"is async; run it through exec"* ]]
ok "the CLI runs the async function locally and exits with its answer" $?

# A sync function still goes to the server: its command row is in the server log.
out=$(GONGGA_SESSION=reader "${cli[@]}" '{"name":"quick","skill":"asink","args":{"text":"via-sync"}}' 2>&1)
code=$?
say "$out"
[[ $code == 0 && "$out" == *"SYNC_ANSWER:via-sync"* ]]
ok "a sync function still answers through the server" $?
slow_commands=$(grep -c 'command=slow' "$log" 2>/dev/null || true)
quick_commands=$(grep -c 'command=quick' "$log" 2>/dev/null || true)
[[ "$slow_commands" == 1 && "$quick_commands" == 1 ]]
ok "only the refused slow call reached the command layer; quick was forwarded" $?

# A turn's tool call is the other half of the skill contract: the model reaches a
# skill through `gongga_cli`, and sees the answer as the XML envelope of
# `{ok, result}` -- the string verbatim, not as one escaped JSON string.
fake_up "gongga_cli" '{"cmd":{"name":"quick","skill":"asink","args":{"text":"via-model"}}}'
"${cli[@]}" '{"name":"send_message","args":{"session":"reader","message":"ask the skill"}}' >/dev/null 2>&1
wait_turn reader || { say "the skill turn never ended"; fails=$((fails + 1)); }
projected=$(last_projected_tool reader)
say "$projected"
[[ "$projected" == *'<ok>true</ok>'* && "$projected" == *'<result><![CDATA[SYNC_ANSWER:via-model]]></result>'* ]]
ok "a skill's string answer is the result element of the XML envelope" $?

# A cap that replaces the answer projects the notice it wrote, never the discarded
# long text: the notice is readable and the old string cannot leak past max_output.
capped_args=$("$root/scripts/uv-python.sh" -c 'import json; print(json.dumps({"cmd":{"name":"quick","skill":"asink","args":{"text":"x"*500}},"max_output":80,"description":"cap the skill answer"}))')
fake_up "gongga_cli" "$capped_args"
"${cli[@]}" '{"name":"send_message","args":{"session":"reader","message":"ask for a capped skill"}}' >/dev/null 2>&1
wait_turn reader || { say "the capped skill turn never ended"; fails=$((fails + 1)); }
capped=$(last_projected_tool reader)
say "$capped"
[[ "$capped" == *'<result><![CDATA['* && "$capped" == *"over this call's cap of 80"* && "$capped" != *"xxxxxxxxxx"* ]]
ok "a capped skill answer projects the cap notice and never the discarded text" $?

# The model's own door: exec starts the CLI as a channel and owns its wait. The
# async function answers in that process, so one call observes both the output and
# the process's exit code.
fake_up "exec" '{"bin":"gongga_cli","args":["{\"name\":\"slow\",\"skill\":\"asink\",\"args\":{\"text\":\"via-channel\",\"seconds\":1}}"],"id":"/asink/1","persistent":true,"wait":30000}'
"${cli[@]}" '{"name":"send_message","args":{"session":"reader","message":"start the async channel"}}' >/dev/null 2>&1
wait_turn reader || { say "the channel turn never ended"; fails=$((fails + 1)); }
answer=$(channel_result)
final=$answer
say "$answer"
[[ "$answer" == *"ASYNC_ANSWER:via-channel"* && "$final" == *"exit=0"* ]]
ok "an exec channel holds the CLI wait and reads its answer back" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then
  printf 'PASS · async-skill · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · async-skill · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"
  exit 1
fi
