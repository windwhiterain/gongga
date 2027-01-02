#!/usr/bin/env bash
# The history outline: a turn's end states its answer's row, `ls_outline` reads the
# nodes, the client draws them, the key marks are server state, and a jump places
# the answer. A real server, the fake LLM, real `gongga-client` children over the
# pipe, and a restart: the nodes and their marks outlive the process and are shared
# by every client.
#
# One verdict line at the end. `-v` prints each check.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/outline-home"
client_a="$work/outline-client-a"
client_b="$work/outline-client-b"
log="$work/outline.log"
roster="$work/outline-roster.toml"
verbose=${1:-}

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }
server_bin="$bin/gongga-server"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
client_bin="$bin/gongga-client"; [[ -x "$client_bin" ]] || client_bin="$bin/gongga-client.exe"

free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
# Whose server this is: the home is the identity. Every server (and its env
# wrapper) whose command line names THIS unique temp home is ours; nothing else is
# touched. The pattern is asserted non-empty first -- an empty pattern matches all.
serving_tree() {
  local home_win; home_win=$(cygpath -m "$home")
  [[ -n "$home_win" ]] || return 0
  "$root/scripts/uv-python.sh" - "$home_win" <<'PY'
import subprocess, sys
h = sys.argv[1]
if not h.strip():
    sys.exit(0)
out = subprocess.run(
    ["powershell", "-NoProfile", "-Command",
     "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId)|$($_.ParentProcessId)|$($_.Name)|$($_.CommandLine)\" }"],
    capture_output=True, text=True).stdout
procs = {}
for line in out.splitlines():
    parts = line.strip().split("|", 3)
    if len(parts) == 4 and parts[0].isdigit():
        procs[int(parts[0])] = (int(parts[1]) if parts[1].isdigit() else 0, parts[2], parts[3])
mine = {p for p, (par, name, cmd) in procs.items()
        if h in cmd and name in ("gongga-server.exe", "env.exe")}
def depth(p):
    d, cur = 0, p
    while cur in procs and procs[cur][0] in mine and d < 10:
        cur = procs[cur][0]; d += 1
    return d
for p in sorted(mine, key=depth):
    sys.stdout.buffer.write((str(p) + "\n").encode())
PY
}
wait_listening() {
  for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && return 0; sleep 0.2; done
  return 1
}

port=$(free_port); fake_port=$(free_port); fake_pid=""; server_pid=""
cleanup() {
  for pid in $(serving_tree); do alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1; done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  sleep 2
  rm -rf "$home" "$client_a" "$client_b" 2>/dev/null || {
    sleep 2
    rm -rf "$home" "$client_a" "$client_b" 2>/dev/null || echo "note: $home is still held by a process" >&2
  }
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home" "$client_a" "$client_b"; mkdir -p "$home" "$client_a" "$client_b"
# The checkout under test, not the running home: a worktree has its own submodule,
# and a test must not depend on what somebody's home installed. A clone, not a copy:
# the submodule's `.git` is a file pointing outside it, which the server refuses.
git clone -q --no-hardlinks "$root/ship" "$home/ship" 2>/dev/null
: > "$log"

# The endpoint refuses this model id, which is how a failed turn is produced fast.
# Its knobs are read at its own startup, so this is set before the fake starts.
export FAKE_LLM_FAIL_MODEL="fail-fake"
"$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/outline-fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/outline-fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/outline-fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/outline-fake.pid" 2>/dev/null)

cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "OUTLINE_SELFTEST_KEY"
cache_ttl_tiers = { "5m" = 300, "1h" = 3600 }

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

  [[provider.model]]
  id = "fail-fake"
  name = "Fake Fail"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML

export GONGGA_HOME="$home"
export GONGGA_PROVIDERS_CATALOG="$roster" GONGGA_KEY="outline-selftest" OUTLINE_SELFTEST_KEY=sk-fake
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  -u GONGGA_CLIENT_HOME -u GONGGA_HTTP \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do [[ -s "$home/server.lock" && -s "$home/server.http" ]] && break; sleep 0.2; done
wait_listening || { echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }
server_pid=$(child_pid)

cat > "$work/outline-drive.py" <<'PY'
import json, os, queue, re, subprocess, sys, threading, time

root, work, home, client_a, client_b, addr, key, server_bin, client_bin, port, log = sys.argv[1:12]
checks = []

def ok(name, passed, detail=""):
    checks.append((name, bool(passed)))
    print("  %s %s%s" % ("ok  " if passed else "FAIL", name, ("  " + detail) if detail else ""))

def read(path):
    try:
        with open(path, encoding="utf-8") as f: return f.read()
    except OSError: return ""

def wait_for(pred, timeout=30):
    end = time.time() + timeout
    while time.time() < end:
        if pred(): return True
        time.sleep(0.2)
    return False

SCRUB = {"GONGGA_MODEL", "GONGGA_PROVIDER", "GONGGA_BASE_URL", "GONGGA_API_KEY",
         "GONGGA_API_KEY_ENV", "GONGGA_SERVER", "GONGGA_BIND", "GONGGA_SESSION",
         "GONGGA_CLI", "GONGGA_REMOTE", "GONGGA_REMOTE_CWD", "GONGGA_CLIENT_HOME",
         "GONGGA_HTTP"}

def cli_raw(cmd):
    """One command through the home's CLI; its whole stdout."""
    return subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", read(os.path.join(home, "server.http")).strip(), json.dumps(cmd)],
        capture_output=True, text=True, timeout=60).stdout

def cli(cmd):
    """One command through the home's CLI; the cmd_result event, parsed.

    The CLI prints each event wrapped: {"t":"event","v":{"event":{...}}}; a
    cmd_result is the inner event, never the envelope."""
    result = None
    for line in cli_raw(cmd).splitlines():
        try: d = json.loads(line)
        except ValueError: continue
        ev = d.get("v", {}).get("event", d) if d.get("t") == "event" else d
        if ev.get("t") == "cmd_result": result = ev
    return result

def rows_of(result):
    """ls_session answers with its rows as a JSON array."""
    if not result: return []
    rows = result.get("result")
    if isinstance(rows, str):
        try: return json.loads(rows)
        except ValueError: return []
    return rows if isinstance(rows, list) else []

def status_of(name):
    for row in rows_of(cli({"name": "ls_session", "args": {"path": name}})):
        if row.get("name") == name: return row.get("status")
    return None

def turn_done(name, want):
    return wait_for(lambda: status_of(name) == want, 60)

def outline(name):
    result = cli({"name": "ls_outline", "args": {"session": name}})
    if not result or not result.get("ok"): return None
    answer = result.get("result")
    if isinstance(answer, str):
        try: answer = json.loads(answer)
        except ValueError: return None
    return (answer or {}).get("nodes") if isinstance(answer, dict) else (answer or [])

def make_session(name, model):
    cli({"name": "set_session",
         "args": {"id": name, "config": {"model_config": {"model": model}}}})

def send(name, message):
    cli({"name": "send_message", "args": {"session": name, "message": message}})

# -- the server's nodes ---------------------------------------------------------

make_session("outline/one", "fake/flash-fake")
send("outline/one", "first question")
ok("the first turn ends idle with one node",
   wait_for(lambda: len(outline("outline/one") or []) == 1 and status_of("outline/one") == "Idle", 60),
   str(status_of("outline/one")))
nodes = outline("outline/one")
ok("a turn's end states one node", isinstance(nodes, list) and len(nodes) == 1, json.dumps(nodes))
node1 = nodes[0] if nodes else {}
ok("the node names turn 1 and the answer's first line",
   node1.get("turn") == 1 and node1.get("label") == "hello from the fake model",
   json.dumps(node1))
raw = cli_raw({"name": "get_trajectory",
               "args": {"session": "outline/one", "range": "%d:%d" % (node1.get("index", 0), node1.get("index", 0))}})
ok("the node's row is the stored assistant answer",
   '"ok":true' in raw.replace(" ", "") and "hello from the fake model" in raw,
   raw[:120])

send("outline/one", "second question")
ok("the second turn ends idle with two nodes",
   wait_for(lambda: len(outline("outline/one") or []) == 2 and status_of("outline/one") == "Idle", 60))
nodes = outline("outline/one") or []
ok("two turns, two nodes in turn order",
   [n.get("turn") for n in nodes] == [1, 2]
   and nodes[0].get("index", 0) < nodes[1].get("index", 0), json.dumps(nodes))
node2 = nodes[1] if len(nodes) > 1 else {}

make_session("outline/fail", "fake/fail-fake")
send("outline/fail", "a request the provider refuses")
ok("the refused turn ends in error", turn_done("outline/fail", "Error"))
ok("a failed turn states no node", outline("outline/fail") == [], json.dumps(outline("outline/fail")))

# -- the nodes outlive the process ----------------------------------------------

pid = read(os.path.join(home, "server.lock")).strip()
if pid.isdigit():
    subprocess.run(["taskkill", "/PID", pid, "/F"], capture_output=True)
wait_for(lambda: not os.path.exists(os.path.join(home, "server.lock"))
         or read(os.path.join(home, "server.lock")).strip() != pid, 15)
env = {k: v for k, v in os.environ.items() if k not in SCRUB}
srv = subprocess.Popen([server_bin, "--home", home, "--bind", "127.0.0.1:" + port, "--log", "info"],
                       stdout=open(log, "ab"), stderr=subprocess.STDOUT, env=env)
ok("the server comes back", wait_for(lambda: status_of("outline/one") == "Idle", 60))
again = outline("outline/one") or []
ok("the nodes survive the restart",
   [(n.get("turn"), n.get("index")) for n in again]
   == [(n.get("turn"), n.get("index")) for n in nodes], json.dumps(again))

# -- the client draws them and keeps its own marks -------------------------------

class Client:
    def __init__(self, client_home, tag):
        self.err = open(os.path.join(work, "outline-%s.err" % tag), "ab", buffering=0)
        self.p = subprocess.Popen(
            [client_bin, "--client_only", "--home", home, "--client-home", client_home,
             "--server", addr, "--key", key, "--parent", "990009"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err)
        self.q = queue.Queue(); self.frames = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.p.stdout:
            line = raw.decode("utf-8", "replace").rstrip("\r\n")
            if line: self.q.put(line)
        self.q.put(None)

    def send(self, obj):
        self.p.stdin.write((json.dumps(obj) + "\n").encode()); self.p.stdin.flush()

    def submit(self, line):
        self.send({"intent": "submit", "line": line})

    def wait(self, pred, timeout=40, since=0):
        end = time.time() + timeout
        while True:
            for f in self.frames[since:]:
                if pred(f): return f
            left = end - time.time()
            if left <= 0: return None
            try: line = self.q.get(timeout=min(left, 0.25))
            except queue.Empty: continue
            if line is None: return None
            try: f = json.loads(line)
            except ValueError: continue
            self.frames.append(f)

    def close(self):
        try:
            self.send({"intent": "quit"})
            self.p.wait(timeout=10)
        except Exception:
            self.p.kill()
        self.err.close()

def outline_frame(client, name, pred, since=0):
    return client.wait(
        lambda f: f.get("type") == "outline" and f.get("window") == name and pred(f.get("nodes", [])),
        40, since)

def marks_of(client_home):
    """No mark lives in client.toml any more: the outline's marks are server state."""
    return "outline_mark" in read(os.path.join(client_home, "client.toml"))

a = Client(client_a, "a")
try:
    a.submit('/set_render_session --session "outline/one" --show true')
    a.send({"intent": "room", "windows": [["outline/one", 40]]})
    f = outline_frame(a, "outline/one", lambda ns: len(ns) == 2)
    ok("the client draws the outline it fetched",
       f is not None and all(n.get("marked") is False for n in f.get("nodes", [])),
       json.dumps(f))

    since = len(a.frames)
    a.submit('/set_outline_mark --session "outline/one" --index %d --marked true' % node2.get("index", 0))
    f = outline_frame(a, "outline/one",
                      lambda ns: any(n.get("index") == node2.get("index") and n.get("marked") for n in ns),
                      since)
    ok("a key mark republishes the outline with the node marked", f is not None,
       json.dumps(f) if f else json.dumps(a.frames[since:])[:800])
    ok("the mark is server state, stated by ls_outline",
       wait_for(lambda: any(n.get("index") == node2.get("index") and n.get("marked")
                            for n in (outline("outline/one") or [])), 10),
       json.dumps(outline("outline/one")))
    ok("client.toml holds no outline mark", not marks_of(client_a),
       read(os.path.join(client_a, "client.toml")))

    since = len(a.frames)
    a.submit('/jump_to --session "outline/one" --index %d' % node1.get("index", 0))
    j = a.wait(lambda f: f.get("type") == "jump" and f.get("window") == "outline/one", 40, since)
    ok("a jump places the answer's row", j is not None and j.get("index") == node1.get("index"),
       json.dumps(j))

    b = Client(client_b, "b")
    try:
        b.submit('/set_render_session --session "outline/one" --show true')
        b.send({"intent": "room", "windows": [["outline/one", 40]]})
        f = outline_frame(b, "outline/one",
                          lambda ns: any(n.get("index") == node2.get("index") and n.get("marked") for n in ns))
        ok("another client sees the same mark", f is not None, json.dumps(f))
    finally:
        b.close()
finally:
    a.close()

a2 = Client(client_a, "a2")
try:
    a2.submit('/set_render_session --session "outline/one" --show true')
    a2.send({"intent": "room", "windows": [["outline/one", 40]]})
    f = outline_frame(a2, "outline/one",
                      lambda ns: any(n.get("index") == node2.get("index") and n.get("marked") for n in ns))
    ok("the mark outlives the client", f is not None, json.dumps(f))
finally:
    a2.close()

# The mark is a row of `outline_marks`: it outlives the server that stated it.
pid = read(os.path.join(home, "server.lock")).strip()
if pid.isdigit():
    subprocess.run(["taskkill", "/PID", pid, "/F"], capture_output=True)
wait_for(lambda: not os.path.exists(os.path.join(home, "server.lock"))
         or read(os.path.join(home, "server.lock")).strip() != pid, 15)
env = {k: v for k, v in os.environ.items() if k not in SCRUB}
srv = subprocess.Popen([server_bin, "--home", home, "--bind", "127.0.0.1:" + port, "--log", "info"],
                       stdout=open(log, "ab"), stderr=subprocess.STDOUT, env=env)
ok("the server comes back with the mark",
   wait_for(lambda: any(n.get("index") == node2.get("index") and n.get("marked")
                        for n in (outline("outline/one") or [])), 60),
   json.dumps(outline("outline/one")))

sys.exit(1 if any(not passed for _, passed in checks) else 0)
PY

FAKE_LLM_FAIL_MODEL="fail-fake" "$root/scripts/uv-python.sh" "$work/outline-drive.py" \
  "$root" "$work" "$home" "$client_a" "$client_b" "127.0.0.1:$port" \
  "outline-selftest" "$server_bin" "$client_bin" "$port" "$log"
result=$?
say "server pid=$server_pid fake pid=$fake_pid"

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $result -eq 0 ]]; then
  echo "PASS · outline · $sha"
else
  echo "FAIL · outline · $sha"
fi
exit $result
