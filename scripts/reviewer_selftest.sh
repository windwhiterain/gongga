#!/usr/bin/env bash
# SPEC's auto-review, on a real server with a fake provider: a skill declares a
# subscription the server arms on config opt-in, and the `reviewer` skill reviews a
# done turn through a `@reviewer` subagent.
#
#   A  reviewer_config.auto=true arms declared/reviewer/review_on_turn_end, anchored,
#      persistent, narrowed to outcome=done mode=all
#   B  a done turn in all mode creates <caller>/@reviewer and sends it the answer
#   C  the reviewer's first message injects @skill(reviewer) (its SKILL.md body)
#   D  the verdict returns to the caller as context, not as a new turn (no chain)
#   E  the reviewer child inherits no reviewer_config, so it is never itself reviewed
#   F  reviewer_config.auto=false disarms the declared subscription
#   G  a done turn in read mode does not fire (when.mode=all fails)
#   H  manual review() creates/reuses the reviewer without auto
#
# One server lifecycle, one fake endpoint, one temporary home. `--keep` leaves the home.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/reviewer-home"
project="$work/reviewer-project"
log="$work/reviewer.log"
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
hard() {
  printf '  FAIL %s\n' "$1" >&2
  [[ -n "${log:-}" && -f "$log" ]] && tail -20 "$log" >&2
  exit 1
}

[[ -x "$bin/gongga-server.exe" ]] || { echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_tcp() { for _ in $(seq 1 100); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
wait_listening() { for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$1" "$2" && return 0; sleep 0.2; done; return 1; }
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
query() { "$root/scripts/uv-python.sh" - "$home" "$1" <<'INNER'
import sqlite3, sys
db = sqlite3.connect("file:%s/gongga.db?mode=ro" % sys.argv[1], uri=True)
for row in db.execute(sys.argv[2]):
    print("|".join("" if v is None else str(v) for v in row))
INNER
}
server_pid=""; fake_pid=""
cleanup() {
  for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  rm -f "$work/reviewer-fake.pid"
  sleep 1
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$home" || echo "note: $home is still held" >&2
  rm -rf "${remote:-}"
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
rm -rf "$home" "$project" "$log"
[[ -f "$home/gongga.db" ]] && hard "a previous run still holds $home"

mkdir -p "$home" "$project"
# A scratch remote carrying only the official branch: the main checkout's ship also
# holds other sessions' feature branches, and content resolution picks the newest
# commit that speaks this build's protocol across every ref -- a divergent branch
# without the skill under test would win. A single-branch bare remote keeps the
# resolution on the branch that has it.
remote="$work/reviewer-remote.git"
rm -rf "$remote"
git clone -q --bare --single-branch --branch main "$root/ship" "$remote"
export GONGGA_SHIP_URL="$remote"
[[ -d "$home/ship/.git" ]] || git clone -q "$GONGGA_SHIP_URL" "$home/ship"
# The working-tree bytes of the skills under test, the way a home installs them.
mkdir -p "$home/ship/skills"
for skill in reviewer subagent gongga; do
  rm -rf "$home/ship/skills/$skill"
  cp -r "$root/ship/skills/$skill" "$home/ship/skills/$skill"
done
cp -r "$root/ship/config/config.toml" "$home/config.toml" 2>/dev/null

port=$(free_port); fake_port=$(free_port)
export GONGGA_HOME="$home"
export GONGGA_SERVER="127.0.0.1:$port"
export PATH="$home/bin:$bin:$PATH"
export FAKE_LLM_TOOL=bash
export FAKE_LLM_TOOL_ARGS='{"command":"echo hi","name":"default"}'
"$root/scripts/uv-python.sh" - "$root" "$work" "$fake_port" <<'INNER' &
import os, runpy, sys
root, work, port = sys.argv[1], sys.argv[2], sys.argv[3]
open(os.path.join(work, "reviewer-fake.pid"), "w").write(str(os.getpid()))
sys.argv = [os.path.join(root, "scripts/fake_llm.py"), port]
runpy.run_path(sys.argv[0], run_name="__main__")
INNER
for _ in $(seq 1 50); do [[ -s "$work/reviewer-fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/reviewer-fake.pid" 2>/dev/null)
wait_tcp "$fake_port" || hard "the fake endpoint never answered"

cat > "$work/reviewer-roster.toml" <<TOML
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
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$work/reviewer-roster.toml"
export FAKE_API_KEY=sk-fake

# GONGGA_HOME stays pointed at this temp home: the server's skill roots read it, so
# the declared watches come from this home's own skills, not the machine's live home.
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_SERVER -u GONGGA_HTTP -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
wait_listening "$port" "$log" || hard "the server never listened"
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http_endpoint" ]] || hard "the server published no HTTP endpoint"
export GONGGA_HTTP="$http_endpoint"
server_pid=$(tr -d '\r\n' < "$home/server.lock")
cli=("$home/bin/gongga-cli" --home "$home" --server "$http_endpoint" --key "$(tr -d '\r\n' < "$home/server.key")")

await() { local n; for _ in $(seq 1 240); do n=$(grep -cE "turn end session=$1( |$)" "$log"); [[ $n -ge $2 ]] && return 0; sleep 0.5; done; echo "  note: $1 has $n turn end(s), wanted $2" >&2; return 1; }
turns_of() { grep -cE "turn end session=$1( |$)" "$log"; }
model='"model_config":{"model":"fake/flash-fake","ctx_limit":"20%"}'
cwd='"workspace":{"cwd":"'"$(native "$project")"'"}'

# --- A: the opt-in arms the declared subscription ------------------------------
"${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{'"$model"','"$cwd"',"reviewer_config":{"auto":true}}}}' >"$work/a.out" 2>&1
grep -q '"ok":true' "$work/a.out"; a_ok=$?
[[ $a_ok == 0 ]]; ok "A set_session takes the declared reviewer_config field" $?
armed=$(query "select name, pattern, persistent from subscriptions where session='probe' and name='declared/reviewer/review_on_turn_end'")
[[ "$armed" == 'declared/reviewer/review_on_turn_end|^turn_end:probe$|1' ]]
ok "A arms the anchored, persistent watch: $armed" $?
when=$(query "select json_extract(action,'\$.when.mode'), json_extract(action,'\$.when.outcome') from subscriptions where session='probe' and name='declared/reviewer/review_on_turn_end'")
[[ "$when" == 'all|done' ]]; ok "A narrowed to mode=all outcome=done: $when" $?

# --- B/C/D/E: a done turn fires the review -------------------------------------
"${cli[@]}" '{"name":"send_message","args":{"session":"probe","message":"Start. Answer done."}}' >"$work/b.out" 2>&1
await probe 1 || hard "the caller's turn never ended"
await 'probe/@reviewer' 1 || hard "the reviewer's turn never ended"
[[ "$(query "select count(*) from sessions where name='probe/@reviewer'")" == "1" ]]
ok "B the reviewer subagent exists once under the caller" $?
brief=$(query "select json_extract(display,'\$.text') from messages where session_id=(select id from sessions where name='probe/@reviewer') and kind='text' order by [index] limit 1")
[[ "$brief" == *"@skill(reviewer)"* && "$brief" == *"O(log n)"* ]]
ok "C the first message injects the reviewer prose: $(printf '%s' "$brief" | head -c 80)" $?
sleep 1
verdict=$(query "select count(*) from messages where session_id=(select id from sessions where name='probe') and kind='inject' and display like '%reviewed your turn%'")
[[ "$verdict" -ge 1 ]]; ok "D the verdict reached the caller as context: $verdict" $?
[[ "$(turns_of probe)" == "1" ]]; ok "D and started no new caller turn (no chain): $(turns_of probe)" $?
[[ "$(query "select count(*) from subscriptions where session='probe/@reviewer' and name like 'declared/%'")" == "0" ]]
ok "E the reviewer child inherits no review watch" $?
[[ "$(query "select json_extract(extensions,'\$.reviewer_config') from sessions where name='probe/@reviewer'")" == "" ]]
ok "E and no reviewer_config of its own" $?

# --- F: clearing auto disarms --------------------------------------------------
"${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"reviewer_config":{"auto":false}}}}' >"$work/f.out" 2>&1
[[ "$(query "select count(*) from subscriptions where session='probe' and name='declared/reviewer/review_on_turn_end'")" == "0" ]]
ok "F auto=false disarms the declared watch" $?

# --- G: read mode does not fire ------------------------------------------------
"${cli[@]}" '{"name":"set_session","args":{"id":"readprobe","config":{'"$model"','"$cwd"',"reviewer_config":{"auto":true}},"mode":"read"}}' >"$work/g.out" 2>&1
"${cli[@]}" '{"name":"send_message","args":{"session":"readprobe","message":"Start. Answer done."}}' >"$work/g-msg.out" 2>&1
await readprobe 1 || hard "the read-mode turn never ended"
sleep 1
[[ "$(query "select count(*) from sessions where name='readprobe/@reviewer'")" == "0" ]]
ok "G a done turn in read mode is not reviewed" $?

# --- H: manual review without auto ---------------------------------------------
"${cli[@]}" '{"name":"set_session","args":{"id":"manual","config":{'"$model"','"$cwd"'}}}' >"$work/h.out" 2>&1
env -u GONGGA_SESSION "${cli[@]}" '{"name":"review","skill":"reviewer","args":{"session":"manual"}}' >"$work/h-review.out" 2>&1
grep -q 'review sent to manual/@reviewer' "$work/h-review.out"; h_ok=$?
[[ $h_ok == 0 ]]; ok "H manual review() names the reviewer: $(head -1 "$work/h-review.out")" $?
await 'manual/@reviewer' 1 || hard "the manual reviewer's turn never ended"
[[ "$(query "select count(*) from sessions where name='manual/@reviewer'")" == "1" ]]
ok "H and the reviewer exists without auto" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · reviewer-skill · %s\n' "$sha"; else printf 'FAIL · reviewer-skill · %s (%d)\n' "$sha" "$fails"; exit 1; fi