#!/usr/bin/env bash
# A completion's candidates stand in the operator's order: what is special to the
# place, the sticky value, the values used before it, then the source's own list.
# A real server, a real `gongga-client` pipe asked with `complete` intents, and the
# `client.toml` that window writes. One server, one client, one verdict.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${STICKY_COMPLETE_BIN:-$root/target/debug}"
work="$root/.dev/sticky-complete-selftest"
home="$work/home"
log="$work/server.log"
roster="$work/roster.toml"
started=$(date +%s)

[[ -x "$bin/gongga-server.exe" && -x "$bin/gongga-client.exe" ]] || { echo "build first: cargo build" >&2; exit 1; }
server_bin="$bin/gongga-server.exe"; client_bin="$bin/gongga-client.exe"

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { [[ -r "$home/server.lock" ]] && tr -d '\r\n' < "$home/server.lock"; }
free_port() { "$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'; }
wait_listening() { for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && return 0; sleep 0.2; done; return 1; }

# The watchdog restarts a killed child in 200ms: kill the supervisor first, named
# by this run's own log, then the child whose pid is in this home's lock.
stop_servers() {
  local watch pid
  watch=$(grep -o 'supervisor=[0-9]*' "$log" 2>/dev/null | head -1 | cut -d= -f2)
  pid=$(child_pid)
  [[ -n "${watch:-}" ]] && alive "$watch" && taskkill //PID "$watch" //T //F >/dev/null 2>&1
  [[ -n "${pid:-}" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  sleep 0.5
}
cleanup() {
  stop_servers; stop_servers
  rm -rf "$work" 2>/dev/null || { sleep 2; rm -rf "$work" 2>/dev/null || echo "note: $work is still held" >&2; }
}
trap cleanup EXIT

mkdir -p "$work"; stop_servers
rm -rf "$home" "$work/ui"; mkdir -p "$home" "$work/a" "$work/b" "$work/empty"; : > "$log"
export GONGGA_HOME="$home"
# A checkout without the content submodule reads the main checkout's.
export GONGGA_SHIP_URL="${GONGGA_SHIP_URL:-C:/resource/gongga/ship}"
cat > "$roster" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "STICKY_COMPLETE_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }

  [[provider.model]]
  id = "pro-fake"
  name = "Fake Pro"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$roster"
export STICKY_COMPLETE_KEY=sk-fake

port=$(free_port)
key=$("$root/scripts/uv-python.sh" -c 'import uuid;print(uuid.uuid4().hex)')
# The server's own directory is empty: a path listed from it lists nothing of its own.
(
  cd "$work/empty" && exec env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
    -u GONGGA_API_KEY_ENV GONGGA_KEY="$key" \
    "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1
) &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
wait_listening || { echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }

w_client=$(cygpath -m "$client_bin"); w_home=$(cygpath -m "$home"); w_work=$(cygpath -m "$work")
"$root/scripts/uv-python.sh" - "$w_client" "$w_home" "$w_work" "127.0.0.1:$port" "$key" <<'PY'
import json, os, queue, sqlite3, subprocess, sys, threading, time, tomllib

client_bin, home, work, addr, key = sys.argv[1:6]
checks = []

def ok(name, passed, detail=""):
    checks.append(bool(passed))
    print("  %s%s%s" % ("ok   " if passed else "FAIL ", name, (" -- " + detail) if detail and not passed else ""))

def poll(read, timeout=25):
    end = time.time() + timeout
    while time.time() < end:
        try:
            value = read()
            if value:
                return value
        except (OSError, ValueError):
            pass
        time.sleep(0.1)
    return None

def file_state():
    with open(os.path.join(work, "ui", "client.toml"), "rb") as handle:
        loaded = tomllib.load(handle)
    sticky = {entry["name"]: entry["value"] for entry in loaded.get("sticky_cmd_arguments", [])}
    used = [(entry["name"], entry["value"]) for entry in loaded.get("used_cmd_arguments", [])]
    return sticky, used

def sessions():
    connection = sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True)
    try:
        return {row[0] for row in connection.execute("select name from sessions")}
    finally:
        connection.close()

def used_first(kind, accept):
    def read():
        for held, value in file_state()[1]:
            if held == kind:
                return value if accept(value) else None
        return None
    return poll(read)

def sticky_is(kind, accept):
    def read():
        value = file_state()[0].get(kind)
        return value if value is not None and accept(value) else None
    return poll(read)

class Peer:
    def __init__(self):
        self.dir = os.path.join(work, "ui"); os.makedirs(self.dir, exist_ok=True)
        self.err = open(os.path.join(work, "client.err"), "ab", buffering=0)
        argv = [client_bin, "--client_only", "--home", self.dir, "--client-home", self.dir,
                "--server", addr, "--key", key, "--parent", "990001"]
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
    def _read(self):
        for raw in self.p.stdout:
            line = raw.decode("utf-8", "replace").rstrip("\r\n")
            if line: self.q.put(line)
        self.q.put(None)
    def submit(self, line):
        self.p.stdin.write((json.dumps({"intent": "submit", "line": line}) + "\n").encode()); self.p.stdin.flush()
    def frame(self, wanted, timeout=25):
        end = time.time() + timeout
        while time.time() < end:
            try: line = self.q.get(timeout=0.25)
            except queue.Empty: continue
            if line is None: return None
            try: frame = json.loads(line)
            except ValueError: continue
            if wanted(frame): return frame
        return None
    def complete(self, line):
        self.p.stdin.write((json.dumps({"intent": "complete", "line": line, "cursor": len(line)}) + "\n").encode()); self.p.stdin.flush()
        return self.frame(lambda frame: frame.get("type") == "completion" and frame.get("line") == line)
    def close(self):
        if self.p.poll() is None:
            self.p.terminate()
            try: self.p.wait(timeout=5)
            except subprocess.TimeoutExpired: self.p.kill(); self.p.wait(timeout=5)
        self.err.close()

def command(name, **args):
    return "/" + name + json.dumps(args)

def labels(frame):
    return [item["label"] for item in frame["items"]] if frame else None

def details(frame):
    return [item["detail"] for item in frame["items"]] if frame else None

def offers(name, line, wanted_labels, wanted_details):
    frame = a.complete(line)
    got, shown = labels(frame), details(frame)
    ok(name, got is not None and got[:len(wanted_labels)] == wanted_labels
       and shown[:len(wanted_details)] == wanted_details, f"got {got} as {shown}")

def models_of(frame):
    return [json.loads(label).get("model") if label.startswith("{") else label.strip('"') for label in labels(frame) or []]

a_dir = f"{work}/a"; b_dir = f"{work}/b"
a = Peer()
try:
    ok("client dialled the server", a.frame(lambda frame: frame.get("type") == "server") is not None)
    # Every line that names a session uses it: the creation order is the use order.
    a.submit(command("new_session", id="main", config={"model_config": {"model": "fake/flash-fake"}}))
    ok("new_session main is accepted, and its model is a use",
       used_first("model", lambda value: value == "fake/flash-fake") is not None
       and poll(lambda: "main" in sessions()) is not None)
    for name in ("work/api", "work/web"):
        a.submit(command("new_session", id=name))
        ok(f"new_session {name} is accepted", poll(lambda name=name: name in sessions()) is not None)
    ok("the last session named is the sticky one", sticky_is("session", lambda value: value == "work/web") is not None)

    # session: sticky, then recently used (newest first), then the source's own list.
    offers("session: sticky, recent, recent, then the source's list",
           '/send_message{"session":"',
           ['"work/web"', '"work/api"', '"main"', '"work/"'],
           ["sticky", "recent", "recent", "session"])
    offers("session under the typed parent: the typed path, then the remembered ones",
           '/send_message{"session":"work/',
           ['"work/"', '"work/web"', '"work/api"'],
           ["path", "sticky", "recent"])
    offers("session: the path already typed is first, the sticky one next",
           '/new_session{"id":"work/w',
           ['"work/w"', '"work/web"'],
           ["path", "sticky"])
    offers("session: a typed fragment the sticky one does not answer hides it",
           '/send_message{"session":"ma',
           ['"ma"', '"main"'],
           ["path", "recent"])

    # model: the entry an accepted set_session stated is the newest use.
    a.submit('/set_session{"id":"main","config":{"model_config":{"model":{"provider":"fake","model":"pro-fake"}}}}')
    ok("set_session stating pro-fake is accepted", sticky_is("model", lambda value: json.loads(value)["model"] == "pro-fake") is not None)
    frame = a.complete('/new_session{"id":"m2","config":{"model_config":{"model":')
    got, shown = models_of(frame), details(frame)
    ok("model: sticky, then recently used, then the roster",
       got[:2] == ["pro-fake", "flash-fake"] and shown[:2] == ["sticky", "recent"], f"got {got} as {shown}")

    # A leaf with no kind of its own remembers through the field above it.
    a.submit(command("set_session", id="main", config={"workspace": {"cwd": a_dir}}))
    ok("workspace a is a use", used_first("workspace", lambda value: json.loads(value)["cwd"] == a_dir) is not None)
    a.submit(command("set_session", id="main", config={"workspace": {"cwd": b_dir}}))
    ok("workspace b is the newest use", used_first("workspace", lambda value: json.loads(value)["cwd"] == b_dir) is not None)
    offers("cwd: the machine prefix is special, then sticky, then recently used",
           '/new_session{"id":"m3","config":{"workspace":{"cwd":"',
           ['"remote://"', f'"{b_dir}"', f'"{a_dir}"'],
           ["another machine's", "sticky", "recent"])
    offers("cwd: the path already typed is first",
           f'/new_session{{"id":"m3","config":{{"workspace":{{"cwd":"{work}/',
           [f'"{work}/"', f'"{b_dir}"', f'"{a_dir}"'],
           ["path", "sticky", "recent"])

    # A structured value is remembered whole: `{}` first, then the sticky object.
    frame = a.complete('/new_session{"id":"m4","config":')
    got, shown = labels(frame), details(frame)
    held = json.loads(got[1]) if got and len(got) > 1 else {}
    ok("config: `{}`, the sticky object, then the ones used before it",
       got is not None and got[0] == "{}" and shown[1:3] == ["sticky", "recent"]
       and held.get("model_config", {}).get("model", {}).get("model") == "pro-fake"
       and held.get("workspace", {}).get("cwd") == b_dir, f"got {got} as {shown}")

    # The value of `set_sticky` completes as the named type does. The set_session
    # lines above named `main`: it is the sticky session now, and the newest use.
    offers("set_sticky value: as the session type, sticky first",
           '/set_sticky{"type":"session","value":',
           ['"main"', '"work/web"', '"work/api"', '"work/"'],
           ["sticky", "recent", "recent", "session"])
    # An entry's own text is the candidate: the object a model is stored as, and
    # the flat word an earlier use left.
    offers("set_sticky value: as the model type, sticky first",
           '/set_sticky{"type":"model","value":',
           ['""', json.dumps(file_state()[0]["model"]), '"fake/flash-fake"'],
           ["value", "sticky", "recent"])

    # The source has the last word: a session that is gone is not offered. A
    # `Session`-typed argument names one, so that use is what the delete outlives.
    a.submit('/ls_subscription{"session":"work/api"}')
    ok("the session a Session argument named was used",
       used_first("session", lambda value: value == "work/api") is not None)
    a.submit('/del_session{"path":"work/api"}')
    ok("del_session work/api is accepted", poll(lambda: "work/api" not in sessions()) is not None)
    def gone_from_the_list():
        frame = a.complete('/send_message{"session":"work/')
        return frame is not None and '"work/api"' not in labels(frame)
    ok("the client's own list no longer names it", poll(gone_from_the_list) is not None)
    offers("a deleted session is not offered, however recently it was used",
           '/send_message{"session":"',
           ['"work/web"', '"main"', '"work/"'],
           ["recent", "recent", "session"])

    # A cleared entry leaves the values used before it.
    a.submit('/del_sticky{"type":"session"}')
    ok("del_sticky session is accepted", poll(lambda: "session" not in file_state()[0]) is not None)
    offers("a cleared sticky entry: recently used first",
           '/send_message{"session":"',
           ['"work/web"', '"main"', '"work/"'],
           ["recent", "recent", "session"])
    a.submit('/del_sticky{"type":"model"}')
    ok("del_sticky model is accepted", poll(lambda: "model" not in file_state()[0]) is not None)
    frame = a.complete('/new_session{"id":"m5","config":{"model_config":{"model":')
    got, shown = models_of(frame), details(frame)
    # The narrower entry is gone; the wider one (`model_config`) still states a
    # model, and the fill would write it -- so the popup offers it as the sticky one.
    ok("a cleared narrow entry: the wider type's value stands as sticky, as the fill does",
       got == ["pro-fake", "flash-fake"] and shown == ["sticky", "recent"], f"got {got} as {shown}")
    # A field a skill declares is published as a `$ref` into the document's own
    # `$defs`, so a reader that did not follow the reference would stop at the field's
    # name; the field's own keys are what the operator writes next.
    frame = a.complete('/set_session{"id":"main","config":{')
    got = labels(frame)
    ok("config: a field a skill declares is offered beside the built-ins",
       got is not None and '"subagent_config":' in got, f"got {got}")
    frame = a.complete('/set_session{"id":"main","config":{"subagent_config":{')
    got = labels(frame)
    ok("a skill-declared field completes through its $ref",
       got is not None and got[:2] == ['"config":', '"roles":'], f"got {got}")
    # The definitions a declared field references carry the server's own annotations:
    # the model leaf inside it completes from the catalog, and the fields come in the
    # server's order rather than a sorted one.
    frame = a.complete('/set_session{"id":"main","config":{"subagent_config":{"config":{')
    got = labels(frame)
    ok("a declared field's SessionConfig keeps the built-ins' order",
       got is not None and got[:3] == ['"model_config":', '"workspace":', '"dream":']
       and '"subagent_config":' in got, f"got {got}")
    frame = a.complete('/set_session{"id":"main","config":{"subagent_config":{"config":{"model_config":{"model":')
    got, shown = models_of(frame), details(frame)
    ok("and its model leaf completes from the catalog",
       got is not None and "pro-fake" in got and "flash-fake" in got, f"got {got} as {shown}")
    frame = a.complete('/set_session{"id":"main","config":{"subagent_config":{"roles":{')
    got = labels(frame)
    ok("the roles object offers the three fixed roles",
       got is not None and got[:3] == ['"advisor":', '"worker":', '"explorer":'], f"got {got}")
finally:
    a.close()

print("PASS" if all(checks) else "FAIL")
sys.exit(0 if all(checks) else 1)
PY
rc=$?
seconds=$(( $(date +%s) - started ))
if [[ $rc -ne 0 ]]; then
  # What a failure needs to be read: the server's log, the client's, and the file it wrote.
  kept="$work-failed"; rm -rf "$kept"; mkdir -p "$kept"
  cp "$log" "$work/client.err" "$work/ui/client.toml" "$kept/" 2>/dev/null
  echo "FAIL · ${seconds}s · build $(git -C "$root" rev-parse --short HEAD) · kept $kept"
  exit 1
fi
echo "PASS · ${seconds}s · build $(git -C "$root" rev-parse --short HEAD)"
