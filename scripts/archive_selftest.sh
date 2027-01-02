#!/usr/bin/env bash
# The session archive: a session inactive for the archive threshold leaves the live
# database for `archive.db` beside it, and a marked session, a watched session and a
# session that still holds work never leave. A real server, the fake LLM, the home
# CLI, one real `gongga-client` child that watches a session, and the files on disk.
#
# One verdict line at the end. `-v` prints each check.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/archive-home"
client_home="$work/archive-client"
log="$work/archive.log"
roster="$work/archive-roster.toml"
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
  rm -rf "$home" "$client_home" 2>/dev/null || {
    sleep 2
    rm -rf "$home" "$client_home" 2>/dev/null || echo "note: $home is still held by a process" >&2
  }
}
trap cleanup EXIT

mkdir -p "$work"
rm -rf "$home" "$client_home"; mkdir -p "$home" "$client_home"
# The checkout under test, not the running home: a worktree has its own submodule,
# and a test must not depend on what somebody's home installed. A clone, not a copy:
# the submodule's `.git` is a file pointing outside it, which the server refuses.
git clone -q --no-hardlinks "$root/ship" "$home/ship" 2>/dev/null
# The home's own config: the shipped one, plus the threshold this test can wait for.
cp "$home/ship/config/config.toml" "$home/config.toml"
"$root/scripts/uv-python.sh" - "$home/config.toml" <<'PY'
import sys
path = sys.argv[1]
lines = [line for line in open(path, encoding="utf-8").read().splitlines()
         if not line.strip().startswith("archive_after_secs")]
out, done = [], False
for line in lines:
    out.append(line)
    if line.strip() == "[session]" and not done:
        out.append("archive_after_secs = 5")
        done = True
assert done, "the shipped config has no [session] table"
open(path, "w", encoding="utf-8", newline="\n").write("\n".join(out) + "\n")
PY
: > "$log"

"$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/archive-fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/archive-fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/archive-fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/archive-fake.pid" 2>/dev/null)

cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "ARCHIVE_SELFTEST_KEY"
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
TOML

export GONGGA_HOME="$home"
export GONGGA_PROVIDERS_CATALOG="$roster" GONGGA_KEY="archive-selftest" ARCHIVE_SELFTEST_KEY=sk-fake
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  -u GONGGA_CLIENT_HOME -u GONGGA_HTTP -u GONGGA_ARCHIVE_AFTER_SECS \
  "$server_bin" --home "$home" --config "$home/config.toml" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do [[ -s "$home/server.lock" && -s "$home/server.http" ]] && break; sleep 0.2; done
wait_listening || { echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }
server_pid=$(child_pid)

cat > "$work/archive-drive.py" <<'PY'
import json, os, queue, sqlite3, subprocess, sys, threading, time

root, work, home, client_home, addr, key, server_bin, client_bin, port, log = sys.argv[1:11]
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

def cli(cmd):
    """One command through the home's CLI; the cmd_result event, parsed."""
    out = subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", read(os.path.join(home, "server.http")).strip(), json.dumps(cmd)],
        capture_output=True, text=True, timeout=60).stdout
    result = None
    for line in out.splitlines():
        try: d = json.loads(line)
        except ValueError: continue
        ev = d.get("v", {}).get("event", d) if d.get("t") == "event" else d
        if ev.get("t") == "cmd_result": result = ev
    return result

def rows_of(result):
    if not result: return []
    rows = result.get("result")
    if isinstance(rows, str):
        try: return json.loads(rows)
        except ValueError: return []
    return rows if isinstance(rows, list) else []

def session_row(name):
    for row in rows_of(cli({"name": "ls_session", "args": {"path": name}})):
        if row.get("name") == name: return row
    return None

def present(name):
    return session_row(name) is not None

def status_of(name):
    row = session_row(name)
    return row.get("status") if row else None

def make_session(name, model="fake/flash-fake"):
    cli({"name": "set_session",
         "args": {"id": name, "config": {"model_config": {"model": model}}}})

def send(name, message):
    cli({"name": "send_message", "args": {"session": name, "message": message}})

def mark(path, marked=True):
    return cli({"name": "mark_path", "args": {"path": path, "marked": marked}})

def marked_paths():
    path = os.path.join(home, "gongga.db")
    conn = sqlite3.connect(path)
    try:
        return sorted(row[0] for row in conn.execute("SELECT path FROM path_marks"))
    except sqlite3.Error:
        return []
    finally:
        conn.close()

def archived_rows(session, table=None):
    path = os.path.join(home, "archive.db")
    if not os.path.exists(path): return []
    conn = sqlite3.connect("file:%s?mode=ro" % path, uri=True)
    try:
        sql = "SELECT table_name, row FROM archived_rows WHERE session = ?"
        args = [session]
        if table:
            sql += " AND table_name = ?"
            args.append(table)
        return conn.execute(sql, args).fetchall()
    except sqlite3.Error:
        return []
    finally:
        conn.close()

def live_rows(session, table, column):
    path = os.path.join(home, "gongga.db")
    conn = sqlite3.connect(path)
    try:
        return conn.execute(
            "SELECT COUNT(*) FROM %s WHERE %s = ?" % (table, column), (session,)
        ).fetchone()[0]
    except sqlite3.Error:
        return -1
    finally:
        conn.close()

class Client:
    def __init__(self, client_home, tag):
        self.err = open(os.path.join(work, "archive-%s.err" % tag), "ab", buffering=0)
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

def outline(name):
    result = cli({"name": "ls_outline", "args": {"session": name}})
    if not result or not result.get("ok"): return None
    answer = result.get("result")
    if isinstance(answer, str):
        try: answer = json.loads(answer)
        except ValueError: return None
    return (answer or {}).get("nodes") if isinstance(answer, dict) else (answer or [])

def turn_ended(name):
    return wait_for(lambda: len(outline(name) or []) >= 1 and status_of(name) == "Idle", 60)

# The client attaches first: a watch names a session that does not exist yet, so
# the one created below is watched from the moment its turn ends.
client = Client(client_home, "watch")
try:
    client.submit('/set_render_session --session "arch/watched" --show true')
    client.send({"intent": "room", "windows": [["arch/watched", 40]]})
    seen = client.wait(lambda f: f.get("type") == "layout", 40)
    ok("a client attaches and watches arch/watched", seen is not None)

    make_session("arch/watched")
    send("arch/watched", "watch me")
    ok("the watched session's turn ends", turn_ended("arch/watched"), str(status_of("arch/watched")))

    make_session("arch/old")
    send("arch/old", "first question")
    ok("the session's turn ends", turn_ended("arch/old"), str(status_of("arch/old")))
    ok("the session is in the live database",
       live_rows("arch/old", "sessions", "name") == 1)

    make_session("arch/pin")
    send("arch/pin", "pin me")
    ok("the pinned session's turn ends", turn_ended("arch/pin"), str(status_of("arch/pin")))
    m = mark("arch/pin", True)
    ok("mark_path pins a session's own path", bool(m and m.get("ok")), json.dumps(m))
    ok("ls_session states the pin",
       wait_for(lambda: (session_row("arch/pin") or {}).get("marked") is True, 10),
       json.dumps(session_row("arch/pin")))

    # A mark is a path: marking a prefix holds every session under it, and the path
    # need not name a session at all.
    make_session("arch/sub/one")
    send("arch/sub/one", "under a marked path")
    ok("the subtree session's turn ends", turn_ended("arch/sub/one"), str(status_of("arch/sub/one")))
    m = mark("arch/sub", True)
    ok("mark_path pins a path no session names", bool(m and m.get("ok")), json.dumps(m))
    ok("the path is in path_marks", wait_for(lambda: "arch/sub" in marked_paths(), 10),
       json.dumps(marked_paths()))
    seen = client.wait(
        lambda f: f.get("type") == "layout"
        and "arch/sub" in ((f.get("layout") or {}).get("marks") or []),
        20)
    ok("the layout a front-end draws from carries the marked path", seen is not None,
       json.dumps(seen or {})[:200])
    ok("ls_session marks the session under the marked path",
       wait_for(lambda: (session_row("arch/sub/one") or {}).get("marked") is True, 10),
       json.dumps(session_row("arch/sub/one")))
    m = mark("arch/none", True)
    ok("a path nothing sits under is marked too",
       bool(m and m.get("ok")) and wait_for(lambda: "arch/none" in marked_paths(), 10),
       json.dumps(marked_paths()))

    make_session("arch/goal")
    cli({"name": "set_goal", "args": {"session": "arch/goal", "prompt": "keep going", "paused": True}})
    ok("the goal session holds a goal", wait_for(lambda: present("arch/goal"), 20),
       json.dumps(session_row("arch/goal")))

    # -- the archive sweep -------------------------------------------------------

    ok("the inactive session leaves the live database",
       wait_for(lambda: not present("arch/old"), 30), json.dumps(session_row("arch/old")))
    rows = archived_rows("arch/old")
    tables = {table for table, _ in rows}
    ok("its rows are in archive.db", {"sessions", "messages"} <= tables, json.dumps(sorted(tables)))
    ok("its rows are gone from the live database",
       live_rows("arch/old", "sessions", "name") == 0
       and live_rows("arch/old", "messages", "session_id") == 0)
    body = [json.loads(row) for table, row in rows if table == "sessions"]
    ok("the archived row is the session's own columns",
       bool(body) and body[0].get("name") == "arch/old" and "active_at" in body[0],
       json.dumps(body[:1])[:200])

    time.sleep(6)
    ok("a marked session is never archived", present("arch/pin"), json.dumps(session_row("arch/pin")))
    ok("every session under a marked path is never archived",
       present("arch/sub/one"), json.dumps(session_row("arch/sub/one")))
    ok("a session holding a goal is never archived", present("arch/goal"),
       json.dumps(session_row("arch/goal")))
    ok("a session watched right now is not archived", present("arch/watched"),
       json.dumps(session_row("arch/watched")))
finally:
    client.close()

# A closed client no longer watches: the session is due at once and is archived.
ok("a session nobody watches is archived",
   wait_for(lambda: not present("arch/watched"), 30), json.dumps(session_row("arch/watched")))

# -- unpinning puts a session back under the clock -------------------------------

m = mark("arch/pin", False)
ok("mark_path unpins the path", bool(m and m.get("ok")), json.dumps(m))
ok("an unpinned session is archived",
   wait_for(lambda: not present("arch/pin"), 30), json.dumps(session_row("arch/pin")))
ok("the archived pin kept its session row",
   len(archived_rows("arch/pin", "sessions")) == 1)

# -- unpinning the path puts every session under it back under the clock ---------

m = mark("arch/sub", False)
ok("mark_path unpins the subtree path", bool(m and m.get("ok")), json.dumps(m))
ok("a session under an unpinned path is archived",
   wait_for(lambda: not present("arch/sub/one"), 30), json.dumps(session_row("arch/sub/one")))
ok("arch/none is still marked and holds no session",
   "arch/none" in marked_paths() and not present("arch/none"), json.dumps(marked_paths()))
m = mark("arch/none", False)
ok("a mark on an empty path is cleared", bool(m and m.get("ok")) and not marked_paths(), json.dumps(marked_paths()))

sys.exit(1 if any(not passed for _, passed in checks) else 0)
PY

"$root/scripts/uv-python.sh" "$work/archive-drive.py" \
  "$root" "$work" "$home" "$client_home" "127.0.0.1:$port" \
  "archive-selftest" "$server_bin" "$client_bin" "$port" "$log"
result=$?
say "server pid=$server_pid fake pid=$fake_pid"

sha=$(cd "$root" && git rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $result -eq 0 ]]; then
  echo "PASS · archive · $sha"
else
  echo "FAIL · archive · $sha"
fi
exit $result
