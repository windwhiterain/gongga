#!/usr/bin/env bash
# A subscription, on a real server: a match runs its command, the command tells the
# session that armed it, and what a stop leaves behind is the durable row.
#
# `mbx test` cannot see any of this -- it is a process, a turn and a round trip.
# What this covers, in order:
#   1. the action reaches the caller: a `send_message` action lands in the session
#      that armed the subscription, and its row is the one the action wrote.
#   2. the event rides the command: `{event.*}` in a string argument is replaced by
#      the matched event's own fields.
#   3. the fixed clock of `cancel`: an event triggered inside the 250ms notice window
#      still matches and its `send_message` is kept as a pending row the next start
#      reads, while a slow action does not hold the stop.
#
# One line of verdict at the end; `-v` prints what each scenario saw.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/subscription-home"
log="$work/subscription.log"
roster="$work/subscription-roster.toml"
ship_src=${GONGGA_SHIP_URL:-$root/ship}
verbose=${1:-}
began=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { # name, condition-result
  if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi
}

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: mbx build -p gongga-server" >&2; exit 1; }
[[ -e "$ship_src/.git" ]] || { echo "no content checkout at $ship_src" >&2; exit 1; }

server_bin="$bin/gongga-server.exe"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server"
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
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

# Every process serving THIS home, whatever this run managed to remember: identity
# is the home in the command line, never the image name -- other servers on this
# machine are the same image.
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(native "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

port=$(free_port)
good_port=$(free_port)
key=$("$root/scripts/uv-python.sh" -c 'import uuid;print(uuid.uuid4().hex)')
server_pid=""
sup=""
fake_pids=""
cleanup() {
  local watch
  watch=$(grep -o 'supervisor=[0-9]*' "$log" 2>/dev/null | head -1 | cut -d= -f2)
  [[ -n "${watch:-}" ]] && alive "$watch" && taskkill //PID "$watch" //T //F >/dev/null 2>&1
  for pid in $(serving_home) "$server_pid" "$sup" $fake_pids; do
    [[ -n "${pid:-}" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  rm -f "$work"/subscription-fake*.pid
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

mkdir -p "$work"
for pid in $(serving_home); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
rm -rf "$home"; mkdir -p "$home"
: > "$log"

# Each pid is written by the program itself: Git Bash's `$!` is an MSYS number, and
# a `taskkill` on it ends a different process.
start_fake() { # pidfile, port
  local pidfile=$1 fake_port=$2
  env FAKE_LLM_DUMP="$work/subscription-dump-$fake_port.jsonl" \
    "$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
    "$pidfile" "$root/scripts/fake_llm.py" "$fake_port" >"$work/subscription-fake-$fake_port.log" 2>&1 &
  local i; for i in $(seq 1 50); do [[ -s "$pidfile" ]] && break; sleep 0.2; done
  fake_pids="$fake_pids $(cat "$pidfile" 2>/dev/null)"
  wait_tcp "$fake_port" || { echo "a fake endpoint never answered on 127.0.0.1:$fake_port" >&2; exit 1; }
}
start_fake "$work/subscription-fake-good.pid" "$good_port"

# One model in the roster, with a price so the session resolves; no cache window,
# so the `wait` action's stated time is not capped.
cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$good_port/v1"

  [[provider.model]]
  id = "sub-flash"
  name = "Sub Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export FAKE_API_KEY=sk-fake

git clone --quiet --no-hardlinks "$ship_src" "$home/ship"
# The template under test may be an uncommitted edit of the content repo: lay the
# working tree's config over the clone, which is the file a server reads.
cp "$ship_src/config/config.toml" "$home/ship/config/config.toml"

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION \
  -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  GONGGA_KEY="$key" GONGGA_HOME="$home" GONGGA_SHIP_URL="$(native "$ship_src")" \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || {
  echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http_endpoint" ]] || { echo "the server published no HTTP endpoint" >&2; exit 1; }
server_pid=$(child_pid)
sup=$(powershell -NoProfile -Command "(Get-CimInstance Win32_Process -Filter 'ProcessId=$server_pid').ParentProcessId" 2>/dev/null | tr -d '\r\n')
say "server pid $server_pid on $port (http $http_endpoint), fake on $good_port"

# The driver owns the whole run, so the notice window is measured from the same
# clock that sent `cancel`: a process started for the second command would spend
# its startup inside the 250ms the server is still accepting.
result=$(env -u GONGGA_KEY -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_SESSION GONGGA_HOME="$home" \
  "$root/scripts/uv-python.sh" - \
  "$(native "$home")" "$(native "$work")" "$(native "$root")" "$http_endpoint" "$key" "$server_pid" <<'PY'
import json, os, sqlite3, subprocess, sys, time

home, work, root, http, key, server_pid = sys.argv[1:7]
server_pid = int(server_pid)
sys.path.insert(0, os.path.join(root, "ship", "skills", "gongga"))
import gongga

checks = []
def ok(name, passed, detail=""):
    checks.append(bool(passed))
    print("  %s%s%s" % ("ok   " if passed else "FAIL ", name, (" -- " + detail) if detail and not passed else ""))

def db():
    return sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True)

def parent_id(conn):
    row = conn.execute("select id from sessions where name = 'parent'").fetchone()
    return row[0] if row else None

def operator_said(needle):
    """Whether an operator message the session holds says `needle`.

    The row's own text, never its display in another shape: a command the server
    ran is also a message row, and its display quotes the command's arguments.
    """
    conn = db()
    try:
        sid = parent_id(conn)
        if sid is None:
            return False
        for (display,) in conn.execute("select display from messages where session_id = ?", (sid,)):
            try:
                data = json.loads(display)
            except ValueError:
                continue
            if isinstance(data, dict) and data.get("role") == "user" and needle in (data.get("text") or ""):
                return True
        return False
    finally:
        conn.close()

def wait_until(read, timeout=30):
    end = time.time() + timeout
    while time.time() < end:
        try:
            value = read()
            if value:
                return value
        except Exception:
            pass
        time.sleep(0.2)
    return None

def event_row(kind, wanted=None):
    conn = db()
    try:
        for (payload,) in conn.execute("select payload from events where kind = ? order by id desc limit 20", (kind,)):
            try:
                data = json.loads(payload)
            except ValueError:
                continue
            if wanted is None or all(data.get(k) == v for k, v in wanted.items()):
                return data
        return None
    finally:
        conn.close()

def alive(pid):
    out = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True, text=True)
    return str(pid) in out.stdout

client = gongga.Client(http, key, session="parent").connect()
try:
    created = client.call(
        "new_session", id="parent",
        config={"model_config": {"model": "fake/sub-flash"}, "workspace": {"cwd": work}},
    )
    ok("a session to hear the news is created", created.ok, created.message)

    # 1. The action reaches the caller: the match runs `send_message` in the
    #    session that armed the subscription, and its turn carries the words.
    armed = client.call(
        "subscribe", pattern="^boom$",
        cmds=[{"name": "send_message", "args": {"message": "the boom arrived", "session": "parent"}}],
        session="parent", id="news", persistant=True,
    )
    ok("a subscription is armed", armed.ok, armed.message)
    client.call("trigger_event", event="boom")
    landed = wait_until(lambda: operator_said("the boom arrived"))
    ok("a match runs its command, and the command reaches the caller", landed)
    outcome = wait_until(lambda: event_row("subscription", {"subscription": "news"}))
    ok("the action's outcome is the one subscription row", outcome is not None and outcome.get("ok") is True and outcome.get("ran") == 1,
       json.dumps(outcome))
    wait_until(lambda: event_row("turn_end"))

    # 2. The event rides the command: the strings name the matched event's fields,
    #    which the server puts there before the command runs.
    armed = client.call(
        "subscribe", pattern="^probe$",
        cmds=[{"name": "send_message",
               "args": {"message": "carried name={event.name} kind={event.kind} session={event.session}", "session": "parent"}}],
        session="parent", id="probe", persistant=True,
    )
    ok("a second subscription is armed", armed.ok, armed.message)
    client.call("trigger_event", event="probe")
    carried = wait_until(lambda: operator_said("carried name=probe kind=probe session=null"))
    ok("the match states its kind and its name, and no session for an unscoped event", carried)
    wait_until(lambda: event_row("turn_end"))

    # 3. The stop is a fixed clock: an event triggered after cancel still matches,
    #    its send_message becomes a durable pending row, and a slow action does not
    #    hold the stop.
    armed = client.call(
        "subscribe", pattern="^late$",
        cmds=[{"name": "send_message", "args": {"message": "notice: {event.name}", "continue": False, "session": "parent"}}],
        session="parent", id="late", persistant=True,
    )
    ok("the late subscription is armed", armed.ok, armed.message)
    armed = client.call(
        "subscribe", pattern="^slow$",
        cmds=[{"name": "trigger_event", "args": {"event": "slow_started"}},
              {"name": "wait", "args": {"time": 12000}},
              {"name": "send_message", "args": {"message": "slow action finished", "session": "parent"}}],
        session="parent", id="slow", persistant=True,
    )
    ok("the slow subscription is armed", armed.ok, armed.message)
    client.call("trigger_event", event="slow")
    started = wait_until(lambda: event_row("slow_started") is not None)
    ok("the slow action ran its first command and is inside its wait", started is not None)

    began = time.time()
    cancelled = client.call("cancel")
    late = client.call("trigger_event", event="late")
    ok("cancel answers ok", cancelled.ok, cancelled.message)
    ok("an event triggered inside the notice window is accepted", late.ok, late.message)
    end = time.time() + 20
    while alive(server_pid) and time.time() < end:
        time.sleep(0.05)
    stopped_ms = int((time.time() - began) * 1000)
    ok("the server stops without waiting for the slow action (%dms)" % stopped_ms,
       not alive(server_pid) and stopped_ms < 6000)

    conn = db()
    try:
        rows = [json.loads(payload) for (payload,) in
                conn.execute("select payload from pending_tasks where session = 'parent'")]
    finally:
        conn.close()
    kept = next((row for row in rows if "notice: late" in json.dumps(row)), None)
    ok("the late match's send_message is a durable pending row", kept is not None and kept.get("continue") is False,
       json.dumps(rows))
    ok("the slow action never reached its last command", not operator_said("slow action finished"))
finally:
    client.close()

print("CHECKS=%d FAILS=%d" % (len(checks), checks.count(False)))
sys.exit(0 if all(checks) else 1)
PY
)
rc=$?
printf '%s\n' "$result"
[[ $rc == 0 && "$result" == *"FAILS=0"* ]]
ok "the driver's scenarios all passed" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
took=$(( $(date +%s) - began ))
if [[ $fails == 0 ]]; then
  printf 'PASS · subscription · %ss · %s\n' "$took" "$sha"
else
  printf 'FAIL · subscription · %d scenario(s) · %ss · %s\n' "$fails" "$took" "$sha"; exit 1
fi
