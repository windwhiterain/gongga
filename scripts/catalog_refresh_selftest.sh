#!/usr/bin/env bash
# A running client receives the catalog when content lands after it connected.
#
# Reproduces the reported gap: a start reads a cached checkout (no reviewer skill) and
# publishes its greeting catalog from it; the background fetch then lands the newer
# content (reviewer installed). The server must re-publish the catalog so the connected
# client sees reviewer_config without reconnecting.
#
#   A  the home starts on a cached checkout without the reviewer skill
#   B  a connected client receives reviewer_config after explicit update_skills
#   C  the server logged the catalog re-publish
#
# One server lifecycle, one temporary home, no LLM (no turn is run). `--keep` leaves it.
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
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() { printf '  FAIL %s\n' "$1" >&2; [[ -f "$log" ]] && tail -20 "$log" >&2; exit 1; }

[[ -x "$bin/gongga-server.exe" ]] || { echo "build first: mbx build" >&2; exit 1; }
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
free_port() { "$root/scripts/uv-python.sh" -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'; }
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home"); posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
server_pid=""
cleanup() {
  for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 1
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$home" "$remote" "$author" || echo "note: $home is still held" >&2
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT
for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
rm -rf "$home" "$remote" "$author" "$log"
[[ -f "$home/gongga.db" ]] && hard "a previous run still holds $home"

mkdir -p "$home"
# A scratch remote whose official tip HAS the reviewer skill. Its base is the commit
# before reviewer, with the current content protocol stated explicitly, so this build
# starts on a catalog without reviewer_config and the background fetch lands the tip.
git clone -q --bare --single-branch --branch main "$root/ship" "$remote"
reviewer_commit=$(git -C "$remote" log --format=%H --diff-filter=A -- skills/reviewer/__init__.py | head -1)
old=$(git -C "$remote" rev-parse "$reviewer_commit~1")
protocol=$(sed -n 's/^protocol = //p' "$root/ship/ship.toml" | head -1)
[[ -n "$protocol" ]] || hard "the content states no protocol"
git clone -q "$remote" "$author"
git -C "$author" checkout -q --detach "$old"
sed -i "s/^protocol = .*/protocol = $protocol/" "$author/ship.toml"
git -C "$author" add ship.toml
git -C "$author" -c user.name='catalog selftest' -c user.email='selftest@example.invalid' \
  commit -q -m 'test: current protocol before reviewer'
base=$(git -C "$author" rev-parse HEAD)
git -C "$author" -c user.name='catalog selftest' -c user.email='selftest@example.invalid' \
  cherry-pick "$reviewer_commit" >/dev/null || hard "could not construct the reviewer tip"
git -C "$author" push -q --force "$remote" HEAD:refs/heads/main \
  || hard "could not publish the scratch history"
rm -rf "$author"
git clone -q "$remote" "$home/ship"
git -C "$home/ship" checkout -q --detach "$base"
cp "$root/ship/config/config.toml" "$home/config.toml" 2>/dev/null
[[ -z "$(git -C "$home/ship" ls-tree HEAD skills/reviewer)" ]]
ok "A the home starts on a cached checkout without the reviewer skill" $?

port=$(free_port)
export GONGGA_HOME="$home"
export GONGGA_SHIP_URL="$(native "$remote")"
export PATH="$home/bin:$bin:$PATH"
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || hard "the server never listened"
server_pid=$(tr -d '\r\n' < "$home/server.lock")

# A connected client keeps its greeting catalog while the background fetch lands reviewer;
# the explicit update_skills command then re-reads the declarations and republishes them.
result=$(env GONGGA_SERVER="127.0.0.1:$port" GONGGA_HOME="$home" "$root/scripts/uv-python.sh" - "$home" "$root" <<'PY'
import os, sys, time
sys.path.insert(0, os.path.join(sys.argv[2], "ship", "skills", "harness-python"))
import gongga
c = gongga.connect()
c.pump(0.3)
def has():
    for row in c.catalog:
        if row.get("name") == "set_session":
            for arg in row.get("args", []):
                if arg.get("name") == "config":
                    return "reviewer_config" in (arg.get("schema") or {}).get("properties", {})
    return False
initial = has()
reviewer_schema = os.path.join(sys.argv[1], "ship", "skills", "reviewer", "schema.json")
end = time.time() + 30
while not os.path.exists(reviewer_schema) and time.time() < end:
    time.sleep(0.2)
if not os.path.exists(reviewer_schema):
    print("INITIAL=%s FINAL=%s reviewer=missing" % (initial, has()))
    sys.exit(1)
reply = c.call("update_skills")
if not reply.ok:
    print("INITIAL=%s FINAL=%s update=%s" % (initial, has(), reply.message))
    sys.exit(1)
republishes = []
end = time.time() + 30
while not has() and time.time() < end:
    for m in c.pump(0.5):
        ev, _ = gongga._event(m)
        if ev.get("t") == "commands":
            props = {}
            for row in ev.get("commands", []):
                if row.get("name") == "set_session":
                    for a in row.get("args", []):
                        if a.get("name") == "config":
                            props = (a.get("schema") or {}).get("properties", {})
            republishes.append("reviewer_config" in props)
final = has()
print("INITIAL=%s FINAL=%s republishes=%s" % (initial, final, republishes))
sys.exit(0 if not initial and final and any(republishes) else 1)
PY
)
rc=$?
echo "  client: $result"
[[ $rc == 0 && "$result" == *"INITIAL=False"* && "$result" == *"FINAL=True"* ]]
ok "B a connected client receives reviewer_config without reconnecting" $?
grep -q "catalog republished" "$log"
ok "C the harness re-published the catalog after it settled the content" $?

# D: the explicit cmd path -- a client calls update_skills and receives the republish.
d_result=$(env GONGGA_SERVER="127.0.0.1:$port" GONGGA_HOME="$home" "$root/scripts/uv-python.sh" - "$root" <<'PY'
import os, sys, time
sys.path.insert(0, os.path.join(sys.argv[1], "ship", "skills", "harness-python"))
import gongga
c = gongga.connect(); c.pump(0.3)
reply = c.call("update_skills")
got = False
end = time.time() + 10
while not got and time.time() < end:
    for m in c.pump(0.5):
        ev, _ = gongga._event(m)
        if ev.get("t") == "commands":
            got = True
print("OK=%s REPUBLISH=%s" % (reply.ok, got))
PY
)
echo "  update_skills: $d_result"
[[ "$d_result" == *"OK=True"* && "$d_result" == *"REPUBLISH=True"* ]]
ok "D update_skills republishes the catalog to a running client" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · catalog-refresh · %s\n' "$sha"; else printf 'FAIL · catalog-refresh · %s (%d)\n' "$sha" "$fails"; exit 1; fi