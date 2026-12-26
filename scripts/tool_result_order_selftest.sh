#!/usr/bin/env bash
# The answer an interrupted call is owed stays behind its call: in the rows a later
# message writes, and in the request a transcript already holds in the wrong order.
#
#   bash scripts/tool_result_order_selftest.sh [server-binary-dir]
#
# A: a step left incomplete with a call and no answer, then a message.
# B: rows already stored `call, user, output`, then a message.
# Both are read out of the request body the fake endpoint dumped.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

started=$(date +%s)
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin=${1:-$root/target/debug}
work="$root/.dev/tool-result-order"
home="$work/home"
log="$work/server.log"
dump="$work/dump.jsonl"
uv="$root/scripts/uv-python.sh"

fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
free_port() {
  "$uv" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$uv" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_tcp() { for _ in $(seq 1 100); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

port=$(free_port); fake_port=$(free_port); fake_pid=""
cleanup() {
  for pid in $(serving_home); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  rm -f "$work/fake.pid"
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

mkdir -p "$work"; rm -rf "$home"; mkdir -p "$home"
cp -r "$HOME/.gongga/ship" "$home/ship" 2>/dev/null
: > "$log"; : > "$dump"

export FAKE_LLM_DUMP="$dump"
"$uv" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/fake.pid" 2>/dev/null)
wait_tcp "$fake_port" || { echo "FAIL · the fake endpoint never answered"; exit 1; }

cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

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
  price = { input = 0, cache_read = 0, output = 0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$work/roster.toml"
export FAKE_API_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_HTTP \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || { echo "FAIL · the server never listened"; tail -5 "$log"; exit 1; }
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null)
key=$(tr -d '\r\n' < "$home/server.key" 2>/dev/null)
[[ -n "$http_endpoint" && -n "$key" ]] || { echo "FAIL · the server named no endpoint or key"; exit 1; }

cli() {
  env -u GONGGA_SESSION -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_CLI -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_HTTP \
    bash "$home/bin/gongga-cli" --home "$home" --server "$http_endpoint" --key "$key" "$@"
}
session() {
  cli '{"name":"set_session","args":{"id":"'"$1"'","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}}}}' 2>&1 | grep -q '"ok":true'
}
send() {
  cli '{"name":"send_message","args":{"session":"'"$1"'","message":"'"$2"'"}}' 2>&1 | head -1
}
turn_ends() { grep -c "turn end session=$1 " "$log" 2>/dev/null || true; }
wait_turn_end() {
  local before=$1 name=$2
  for _ in $(seq 1 200); do [[ "$(turn_ends "$name")" -gt "$before" ]] && return 0; sleep 0.2; done
  return 1
}

# Writes rows straight into the disposable home: the state a panicked turn leaves.
rows() {
  "$uv" - "$home" "$@" <<'INNER'
import json, sqlite3, sys, time

home, mode, name, call_id = sys.argv[1:5]
c = sqlite3.connect(home + "/gongga.db")
sid = c.execute("select id from sessions where name = ?", (name,)).fetchone()[0]
now = int(time.time() * 1000)

def next_index():
    return c.execute("select coalesce(max([index]), 5) from messages where session_id = ?",
                     (sid,)).fetchone()[0] + 1

def add(index, kind, content, display, row_call, turn, step):
    c.execute(
        "insert into messages (session_id, [index], kind, content, display, call_id, turn, step, created_at)"
        " values (?,?,?,?,?,?,?,?,?)",
        (sid, index, kind, json.dumps(content), json.dumps(display), row_call, turn, step, now))

call = {"type": "function_call", "call_id": call_id, "name": "exec",
        "arguments": "{\"bin\":\"bash\",\"args\":[\"-lc\",\"echo hi\"]}"}
call_display = {"call_id": call_id, "name": "exec",
                "arguments": "{\"bin\":\"bash\",\"args\":[\"-lc\",\"echo hi\"]}",
                "turn": 1, "step": 1, "started_at": now}
answer = {"type": "function_call_output", "call_id": call_id,
          "output": "<harness>tool call interrupted</harness>"}
answer_display = {"call_id": call_id, "output": "tool call interrupted", "attachments": [],
                  "turn": 1, "step": 1, "ok": False, "elapsed_ms": 0, "tool": "exec",
                  "by": "harness"}
line = {"role": "user", "content": "the line the message wrote before the repair"}
line_display = {"role": "user", "text": "the line the message wrote before the repair",
                "by": "operator"}

if mode == "incomplete":
    add(next_index(), "tool_call", call, call_display, call_id, 1, 1)
    c.execute("insert into steps (session_id, turn, step, end_index, completed, created_at)"
              " values (?, 1, 1, NULL, 0, ?)", (sid, now))
elif mode == "stored":
    add(next_index(), "tool_call", call, call_display, call_id, 1, 1)
    add(next_index(), "text", line, line_display, None, None, None)
    add(next_index(), "tool_result", answer, answer_display, call_id, 1, 1)
    c.execute("insert into steps (session_id, turn, step, end_index, completed, created_at)"
              " values (?, 1, 1, NULL, 1, ?)", (sid, now))
else:
    raise SystemExit("mode?")
c.commit()
INNER
}

# The last request in the dump, and where its items sit.
places() { # dump call_id first-line-marker
  "$uv" - "$dump" "$1" "$2" <<'INNER'
import json, sys
sys.stdout.reconfigure(newline="\n")
dump, call_id, marker = sys.argv[1:4]
last = None
for raw in open(dump, encoding="utf-8"):
    if raw.strip():
        last = json.loads(raw)
items = last.get("input") or []
def where(pred):
    for at, item in enumerate(items):
        if pred(item):
            return at
    return -1
call = where(lambda i: i.get("type") == "function_call" and i.get("call_id") == call_id)
output = where(lambda i: i.get("type") == "function_call_output" and i.get("call_id") == call_id)
line = where(lambda i: marker in json.dumps(i))
print(call, output, line)
INNER
}

rows_of() { # session, what the rows say, in index order
  "$uv" - "$home" "$1" <<'INNER'
import sqlite3, sys
home, name = sys.argv[1:3]
c = sqlite3.connect(home + "/gongga.db")
sid = c.execute("select id from sessions where name = ?", (name,)).fetchone()[0]
out = []
for kind, call_id, index in c.execute(
        "select kind, call_id, [index] from messages where session_id = ? order by [index]", (sid,)):
    if kind == "tool_call":
        out.append(f"call:{call_id}@{index}")
    elif kind == "tool_result":
        out.append(f"output:{call_id}@{index}")
    elif kind == "text":
        out.append(f"text@{index}")
print(" ".join(out))
INNER
}

# -- A: the message wakes a session whose last step has a call and no answer ---
session probe
ok "the probe session was made" $?
rows incomplete probe call_probe_a
before=$(turn_ends probe)
send probe "the line after the crash" >/dev/null
wait_turn_end "$before" probe
ok "the message started its turn" $?

read -r call_at output_at line_at < <(places call_probe_a "the line after the crash")
[[ "$output_at" -eq $((call_at + 1)) && "$line_at" -gt "$output_at" ]]
ok "A: the request pairs the call with its answer, before the user row (call=$call_at output=$output_at line=$line_at)" $?

grep -q "call:call_probe_a@[0-9]* output:call_probe_a@" <(rows_of probe) &&
  [[ "$(rows_of probe | tr ' ' '\n' | grep -n 'output:call_probe_a' | cut -d: -f1)" -lt \
     "$(rows_of probe | tr ' ' '\n' | grep -n 'text@' | tail -1 | cut -d: -f1)" ]]
ok "A: the stored rows hold the answer before the user row" $?

# -- B: a transcript already stored call, user, output -------------------------
session probe2
ok "the second session was made" $?
rows stored probe2 call_probe_b
before=$(turn_ends probe2)
send probe2 "the second line" >/dev/null
wait_turn_end "$before" probe2
ok "the second message started its turn" $?

read -r call_at output_at line_at < <(places call_probe_b "the line the message wrote before the repair")
read -r _ _ second_at < <(places call_probe_b "the second line")
[[ "$output_at" -eq $((call_at + 1)) && "$line_at" -gt "$output_at" && "$second_at" -gt "$line_at" ]]
ok "B: the request sends the late answer behind its call, then both lines (call=$call_at output=$output_at line=$line_at second=$second_at)" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - started ))
if [[ $fails == 0 ]]; then printf 'PASS · tool-result-order · %ss · %s\n' "$elapsed" "$sha"
else printf 'FAIL · tool-result-order · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1; fi
