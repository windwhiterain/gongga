#!/usr/bin/env bash
# A running client receives the catalog when content lands after it connected.
#
# Reproduces the reported gap: a start reads a cached checkout (no reviewer skill) and
# publishes its greeting catalog from it; the background fetch then lands the newer
# content (reviewer installed). After it settles, the harness refreshes the config and
# republishes the catalog, so the connected client sees reviewer_config without
# reconnecting; update_skills is the explicit command door for the same publication.
#
#   A  the home starts on a cached checkout without the reviewer skill
#   B  a connected client receives reviewer_config without reconnecting
#   C  the harness republished the catalog after it settled the content
#   D  update_skills answers ok and republishes once more
#
# One server lifecycle, one temporary home, one real `gongga-client`, no LLM (no turn
# is run). `--keep` leaves it.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/catalog-home"
log="$work/catalog.log"
remote="$work/catalog-remote.git"
author="$work/catalog-author"
ui="$work/catalog-ui"
roster="$work/catalog-roster.toml"
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() { printf '  FAIL %s\n' "$1" >&2; [[ -f "$log" ]] && tail -20 "$log" >&2; exit 1; }

[[ -x "$bin/gongga-server.exe" && -x "$bin/gongga-client.exe" ]] || { echo "build first: mbx build" >&2; exit 1; }
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
free_port() { "$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'; }
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home"); posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
port=$(free_port)
key=$("$root/scripts/uv-python.sh" -c 'import uuid;print(uuid.uuid4().hex)')
server_pid=""
# The watchdog restarts a killed child in 200ms: kill the supervisor first, named
# by this run's own log, then the pid this home's lock names.
stop_servers() {
  local watch pid
  watch=$(grep -o 'supervisor=[0-9]*' "$log" 2>/dev/null | head -1 | cut -d= -f2)
  [[ -n "${watch:-}" ]] && alive "$watch" && taskkill //PID "$watch" //T //F >/dev/null 2>&1
  for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 0.5
}
cleanup() {
  stop_servers; stop_servers
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$home" "$remote" "$author" "$ui" "$roster" 2>/dev/null || {
    sleep 2
    rm -rf "$home" "$remote" "$author" "$ui" "$roster" 2>/dev/null || echo "note: $home is still held" >&2
  }
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

mkdir -p "$work" "$ui"
stop_servers
rm -rf "$home" "$remote" "$author" "$ui" "$log"
[[ -f "$home/gongga.db" ]] && hard "a previous run still holds $home"

mkdir -p "$home" "$ui"
# A scratch remote whose official tip HAS the reviewer skill. Its base is that same
# tip with the reviewer skill deleted, so the tree still parses under this build's
# ship.toml (an old pre-reviewer commit predates fields the parser requires), this
# build starts on a catalog without reviewer_config, and the background fetch lands
# the tip.
git clone -q --bare --single-branch --branch main "$root/ship" "$remote"
tip=$(git -C "$remote" rev-parse refs/heads/main)
[[ -n "$(git -C "$remote" ls-tree "$tip" skills/reviewer/)" ]] || hard "the content has no reviewer skill"
git clone -q "$remote" "$author"
git -C "$author" checkout -q --detach "$tip"
git -C "$author" rm -q -r skills/reviewer
git -C "$author" add -A
git -C "$author" -c user.name='catalog selftest' -c user.email='selftest@example.invalid' \
  commit -q -m 'test: the content without the reviewer skill'
base=$(git -C "$author" rev-parse HEAD)
git -C "$author" checkout -q "$tip" -- .
git -C "$author" add -A
git -C "$author" -c user.name='catalog selftest' -c user.email='selftest@example.invalid' \
  commit -q -m 'test: the content tip with the reviewer skill'
git -C "$author" push -q --force "$remote" HEAD:refs/heads/main \
  || hard "could not publish the scratch history"
rm -rf "$author"
git clone -q "$remote" "$home/ship"
git -C "$home/ship" checkout -q --detach "$base"
[[ -z "$(git -C "$home/ship" ls-tree HEAD skills/reviewer)" ]]
ok "A the home starts on a cached checkout without the reviewer skill" $?

# One model in the roster so a session resolves; no turn runs, so nothing dials it.
cat > "$roster" <<TOML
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
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML

export GONGGA_HOME="$home"
export GONGGA_SHIP_URL="$(native "$remote")"
export GONGGA_PROVIDERS_CATALOG="$roster"
export FAKE_API_KEY=sk-fake
( cd "$work" && exec env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  GONGGA_KEY="$key" \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 ) &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || hard "the server never listened"
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http" ]] || hard "the server published no HTTP endpoint"
server_pid=$(tr -d '\r\n' < "$home/server.lock")

# A connected client keeps its greeting catalog while the background fetch lands reviewer;
# the explicit update_skills command then re-reads the declarations and republishes them.
result=$(env -u GONGGA_KEY -u GONGGA_HTTP -u GONGGA_SERVER GONGGA_HOME="$home" "$root/scripts/uv-python.sh" - \
  "$(native "$bin/gongga-client.exe")" "$(native "$home")" "$(native "$ui")" "$(native "$root")" \
  "127.0.0.1:$port" "$key" "$http" <<'PY'
import json, os, queue, subprocess, sys, threading, time

client_bin, home, ui, root, addr, key, http = sys.argv[1:8]
sys.path.insert(0, os.path.join(root, "ship", "skills", "gongga"))
import gongga

class Peer:
    def __init__(self):
        self.err = open(os.path.join(ui, "client.err"), "ab", buffering=0)
        argv = [client_bin, "--client_only", "--home", ui, "--client-home", ui,
                "--server", addr, "--key", key, "--parent", "990001"]
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
    def _read(self):
        for raw in self.p.stdout:
            line = raw.decode("utf-8", "replace").rstrip("\r\n")
            if line: self.q.put(line)
        self.q.put(None)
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
        self.p.stdin.write((json.dumps({"intent": "complete", "line": line, "cursor": len(line)}) + "\n").encode())
        self.p.stdin.flush()
        return self.frame(lambda frame: frame.get("type") == "completion" and frame.get("line") == line)
    def offers(self, field):
        frame = self.complete('/set_session{"id":"main","config":{')
        labels = [item["label"] for item in frame["items"]] if frame else None
        return labels is not None and ('"%s":' % field) in labels
    def close(self):
        if self.p.poll() is None:
            self.p.terminate()
            try: self.p.wait(timeout=5)
            except subprocess.TimeoutExpired: self.p.kill(); self.p.wait(timeout=5)
        self.err.close()

peer = Peer()
try:
    if peer.frame(lambda frame: frame.get("type") == "server") is None:
        print("INITIAL=None FINAL=None SETTLED=None dial=failed")
        sys.exit(1)
    initial = peer.offers("reviewer_config")
    schema = os.path.join(home, "ship", "skills", "reviewer", "schema.json")
    end = time.time() + 30
    while not os.path.exists(schema) and time.time() < end:
        time.sleep(0.2)
    if not os.path.exists(schema):
        print("INITIAL=%s LANDED=None FINAL=%s reviewer=missing" % (initial, peer.offers("reviewer_config")))
        sys.exit(1)
    # The harness republishes after it settles the content: the client's own catalog
    # gains reviewer_config with no reconnect and no command from this side.
    end = time.time() + 30
    while not peer.offers("reviewer_config") and time.time() < end:
        time.sleep(0.2)
    landed = peer.offers("reviewer_config")
    client = gongga.connect(http, key=key)
    reply = client.call("update_skills")
    final = peer.offers("reviewer_config")
    print("INITIAL=%s LANDED=%s FINAL=%s UPDATE=%s" % (initial, landed, final, reply.ok))
    sys.exit(0 if (not initial and landed and final and reply.ok) else 1)
finally:
    peer.close()
PY
)
rc=$?
echo "  client: $result"
[[ $rc == 0 && "$result" == *"INITIAL=False"* && "$result" == *"LANDED=True"* && "$result" == *"FINAL=True"* ]]
ok "B a connected client receives reviewer_config without reconnecting" $?
grep -q "config refresh changed the command catalog; republishing" "$log"
ok "C the harness re-published the catalog after it settled the content" $?

# D: the explicit cmd path -- a caller asks update_skills by name and the server
# answers ok and re-publishes once more.
before=$(grep -c "catalog republished" "$log" 2>/dev/null || true)
d_result=$(env -u GONGGA_KEY -u GONGGA_HTTP -u GONGGA_SERVER GONGGA_HOME="$home" "$root/scripts/uv-python.sh" - \
  "$(native "$root")" "$http" "$key" <<'PY'
import os, sys
sys.path.insert(0, os.path.join(sys.argv[1], "ship", "skills", "gongga"))
import gongga
reply = gongga.connect(sys.argv[2], key=sys.argv[3]).call("update_skills")
print("OK=%s MESSAGE=%s" % (reply.ok, reply.message))
PY
)
after=$(grep -c "catalog republished" "$log" 2>/dev/null || true)
echo "  update_skills: $d_result"
[[ "$d_result" == *"OK=True"* && "${after:-0}" -gt "${before:-0}" ]]
ok "D update_skills answers ok and re-publishes the catalog" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · catalog-refresh · %s\n' "$sha"; else printf 'FAIL · catalog-refresh · %s (%d)\n' "$sha" "$fails"; exit 1; fi
