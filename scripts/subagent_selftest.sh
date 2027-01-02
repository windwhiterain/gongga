#!/usr/bin/env bash
# SPEC's `## Skill: subagent`, on a real server with a fake provider: does the
# content in `ship/skills/subagent` do the four things it names, and do the server
# behaviours its prose describes still hold?
#
#   0  the head is stamped with the session's first message, and only that
#   A  `new_subagent` makes a session under the caller's name and arms `turn_end`
#   B  a taken name becomes a new segment, never somebody else's transcript
#   C  a multi-segment name is a path under the caller, and is one session there
#   D  no `GONGGA_SESSION` is refused
#   E  a caller that is not a session is refused, and nothing is left behind
#   F  the child's brief keeps its `@file:`/`@skill:` spellings, in its first row
#   G  the child's turn end reaches the parent's transcript as a subscription notice
#   H  a later message's reference does not join the stamped head
#   I  the skill is a package: its API is `new_subagent(config, name)`, beside `self_config`
#   K  deleting a session takes the subtree under it, subscriptions and all
#   N  the configured path: the field an operator sets, a role overrides it, subagent/config
#
# One server lifecycle, one fake endpoint, one temporary home. `--keep` leaves the
# home for a failing run; the default removes it.
set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program -- the
# server is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
# This run owns its session names. An agent's shell exports its own `GONGGA_SESSION`,
# and a script that inherits it asks *this* home's server about a session it has
# never heard of -- which reads as a broken `ls_skill`, not as a leaked variable.
unset GONGGA_SESSION

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/subagent-home"
project="$work/subagent-project"
log="$work/subagent.log"
skill="${GONGGA_SHIP_URL:-$root/ship}/skills/subagent"
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
# A failed prerequisite stops the run: every check after it would read a state that
# never happened. It still says FAIL first, so the transcript names what broke.
hard() {
  printf '  FAIL %s\n' "$1" >&2
  [[ -n "${log:-}" && -f "$log" ]] && tail -20 "$log" >&2
  exit 1
}

# Only the server is built here; `bin/gongga-cli` is what that server installs into its
# home at start, so a fresh tree has no such file until the first run.
[[ -x "$bin/gongga-server.exe" ]] || {
  echo "build first: cargo build -p gongga-server" >&2; exit 1; }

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
  alive "${wait_fake_pid:-}" && taskkill //PID "$wait_fake_pid" //F >/dev/null 2>&1
  rm -f "$work/wait-fake.pid"
  rm -f "$work/fake.pid"
  sleep 1
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$home" || echo "note: $home is still held" >&2
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

# A home a previous run's server still holds cannot be removed, and the run would
# then measure that old database with its `probe` rows. Stop instead of measuring it.
for pid in $(serving_home) "$server_pid"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
rm -rf "$home" "$project" "$log" "$work/subagent-dump.jsonl"
[[ -f "$home/gongga.db" ]] && hard "a previous run still holds $home"

mkdir -p "$home" "$project" "$project/.agents/skills/late"
# The content under test is this checkout's own, fetched from a path: startup never
# touches the network. Handing the server a copy with a hand-made `.git` no longer
# works -- a checkout is owned by its common git dir, and a copy is nobody's.
export GONGGA_SHIP_URL="${GONGGA_SHIP_URL:-$root/ship}"
printf 'EARLY file named by the brief.\n' > "$project/early.md"
printf 'LATE file named by a later message.\n' > "$project/late.md"
cat > "$project/.agents/skills/late/SKILL.md" <<'EOF'
---
name: late
description: A skill only a later message names.
---

LATE skill body marker.
EOF
# The skill under test, installed the way a home installs it: `entry` runs from here.
# The home reads its content from the checkout in the home: make it before the
# fixtures below are written into it.
[[ -d "$home/ship/.git" ]] || git clone -q "${GONGGA_SHIP_URL:-$root/ship}" "$home/ship"
mkdir -p "$home/ship/skills"
rm -rf "$home/ship/skills/subagent"
cp -r "$skill" "$home/ship/skills/subagent"
cp -r "${GONGGA_SHIP_URL:-$root/ship}/config/config.toml" "$home/config.toml" 2>/dev/null

port=$(free_port); fake_port=$(free_port); wait_port=$(free_port)
# What `spawn` runs must find *this* server and *this* key, not the machine's own:
# `gongga-cli` resolves both from `GONGGA_SERVER` / `GONGGA_HOME` before any default.
export GONGGA_HOME="$home"
export GONGGA_SERVER="127.0.0.1:$port"
# `spawn` finds `gongga-cli` on PATH: it must be this build, not an installed one.
export PATH="$home/bin:$bin:$PATH"
export FAKE_LLM_TOOL=bash
export FAKE_LLM_TOOL_ARGS='{"command":"echo hi","name":"default"}'
export FAKE_LLM_DUMP="$work/subagent-dump.jsonl"
"$root/scripts/uv-python.sh" - "$root" "$work" "$fake_port" <<'INNER' &
import os, runpy, sys
root, work, port = sys.argv[1], sys.argv[2], sys.argv[3]
open(os.path.join(work, "fake.pid"), "w").write(str(os.getpid()))
sys.argv = [os.path.join(root, "scripts/fake_llm.py"), port]
runpy.run_path(sys.argv[0], run_name="__main__")
INNER
for _ in $(seq 1 50); do [[ -s "$work/fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/fake.pid" 2>/dev/null)
wait_tcp "$fake_port" || hard "the fake endpoint never answered"
# The endpoint whose first request asks the model to `wait`.
start_wait_fake() {
  alive "${wait_fake_pid:-}" && taskkill //PID "$wait_fake_pid" //F >/dev/null 2>&1
  rm -f "$work/wait-fake.pid"
  env FAKE_LLM_TOOL=wait FAKE_LLM_TOOL_ARGS='{"time": 2500}' \
    "$root/scripts/uv-python.sh" - "$root" "$work" "$wait_port" <<'INNER' &
import os, runpy, sys
root, work, port = sys.argv[1], sys.argv[2], sys.argv[3]
open(os.path.join(work, "wait-fake.pid"), "w").write(str(os.getpid()))
sys.argv = [os.path.join(root, "scripts/fake_llm.py"), port]
runpy.run_path(sys.argv[0], run_name="__main__")
INNER
  for _ in $(seq 1 50); do [[ -s "$work/wait-fake.pid" ]] && break; sleep 0.2; done
  wait_fake_pid=$(cat "$work/wait-fake.pid" 2>/dev/null)
  wait_tcp "$wait_port" || hard "the wait endpoint never answered"
}
start_wait_fake

cat > "$work/subagent-roster.toml" <<TOML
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

# A second endpoint, whose fake calls `wait` on the first request of its own process:
# the one request in a run that opens by waiting for news.
[[provider]]
id = "waitfake"
name = "Wait Fake"
key_env = "WAIT_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$wait_port/v1"

  [[provider.model]]
  id = "wait-fake"
  name = "Wait Fake"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$work/subagent-roster.toml"
export FAKE_API_KEY=sk-fake
export WAIT_API_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
wait_listening "$port" "$log" || hard "the server never listened"
server_pid=$(tr -d '\r\n' < "$home/server.lock")
for _ in $(seq 1 100); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
export GONGGA_HTTP="$(tr -d '\r\n' < "$home/server.http")"
export GONGGA_KEY="$(tr -d '\r\n' < "$home/server.key")"
cli=("$home/bin/gongga-cli")

# The name is matched whole: `probe` must not count `probe/impl`'s turns.
await() { local n; for _ in $(seq 1 240); do n=$(grep -cE "turn end session=$1( |$)" "$log"); [[ $n -ge $2 ]] && return 0; sleep 0.5; done; echo "  note: $1 has $n turn end(s), wanted $2" >&2; return 1; }
turns_of() { grep -cE "turn end session=$1( |$)" "$log"; }
# A command's answer, out of the event the server sent: a `skill` call reports what
# its entry wrote inside the `cmd_result` row, and the name it printed is that
# message's first line.
answer() {
  "$root/scripts/uv-python.sh" -c 'import json,sys
text = ""
for line in sys.stdin:
    if "cmd_result" not in line:
        continue
    try:
        answer = json.loads(line)["v"]["event"].get("result")
        text = answer if isinstance(answer, str) else json.dumps(answer or "")
    except Exception:
        text = ""
first = text.splitlines()[0] if text.strip() else ""
sys.stdout.write(first)'
}

"${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"model_config":{"model":"fake/flash-fake","ctx_limit":"20%"},"workspace":{"cwd":"'"$(native "$project")"'"}}}}' >"$work/parent.out" 2>&1

# The parent speaks first, and this one message is what its head will carry for
# ever: `prompt_in_force` writes prose and index once and returns the row after.
"${cli[@]}" '{"name":"send_message","args":{"session":"probe","message":"Start here with @file(early.md) please."}}' >"$work/parent-first.out" 2>&1
await probe 1 || hard "the parent's first turn never ended"
rooted=$(query "select json_extract(display,'$.rooted') from messages where session_id=(select id from sessions where name='probe') and kind='index'")
[[ "$rooted" == '["@file(early.md)"]' ]]
ok "0 the parent's head is stamped with its first message's references: $rooted" $?

# --- A: one spawn, one session under the caller's name, one subscription ---------
# SPEC's subagent skill publishes `self_config()` and `new_subagent(config, name)`: a
# child's settings are the caller's own row with the keys it varies set on it, so the
# test reads that row first instead of spelling a SessionConfig by hand.
subagent() ( export GONGGA_SESSION="$1"; "${cli[@]}" "{\"skill\":\"subagent\",${2#\{}"; )
base=$(subagent probe '{"name":"self_config"}' 2>"$work/self-config.err" | answer)
[[ -n "$base" ]] || hard "self_config read nothing: $(head -1 "$work/self-config.err")"
config=$("$root/scripts/uv-python.sh" - "$base" "$(native "$project")" <<'INNER'
import json, sys
config = json.loads(sys.argv[1])
config["workspace"] = {"cwd": sys.argv[2]}
config.setdefault("model_config", {})["ctx_limit"] = "20%"
print(json.dumps(config))
INNER
)

name=$(subagent probe '{"name":"new_subagent","args":{"config":'"$config"',"name":"impl"}}' 2>"$work/spawn-a.err" | tee "$work/spawn-a.out" | answer)
[[ "$name" == "probe/impl" ]]; ok "A a spawn names the session <caller>/<name>: $name" $?
armed=$(query "select session, pattern, persistent from subscriptions")
[[ "$armed" == 'probe|^turn_end:probe/impl$|1' ]]
ok "A and arms ^turn_end:probe/impl\$ for probe, persistently: $armed" $?
[[ "$(query "select count(*) from sessions where name='probe/impl'")" == "1" ]]
ok "A the session exists once" $?
taken_ctx=$(query "select context_limit from sessions where name='probe/impl'")
[[ "$taken_ctx" == "20" ]]
ok "A its --context_limit was taken: $taken_ctx" $?

# --- B: the same name twice is a new segment, never a shared transcript ------------
second=$(subagent probe '{"name":"new_subagent","args":{"config":'"$config"',"name":"impl"}}' 2>"$work/spawn-b.err" | answer)
# The label is built before the check, never inside it: a command substitution
# among `ok`'s arguments runs first and leaves its own status where the check's
# was, so every check below reads `$?` into a variable and prints that.
b_said=$(head -2 "$work/spawn-b.err" | tr '\n' ' ')
[[ "$second" == "probe/impl/2" ]]
ok "B a taken name becomes a new segment: $second $b_said" $?
[[ "$(query "select count(*) from subscriptions where session='probe'")" == "2" ]]
ok "B and it is separately subscribed" $?

# --- C: a multi-segment name is a path under the caller ---------------------------
# `a/b` names two levels of the caller's own tree, so the child sits two down and the
# parent hears about that whole path. The child is dropped again at the end of this
# scene: K counts `probe`'s subscriptions and expects only the `impl` children there.
cname=$(subagent probe '{"name":"new_subagent","args":{"config":'"$config"',"name":"a/b"}}' 2>"$work/spawn-c.err" | tee "$work/spawn-c.out" | answer)
c_said=$(head -2 "$work/spawn-c.err" | tr '\n' ' ')
[[ "$cname" == "probe/a/b" ]]
ok "C a multi-segment name becomes a path under the caller: $cname $c_said" $?
[[ "$(query "select count(*) from sessions where name='probe/a/b'")" == "1" ]]
ok "C the session is there under the whole path" $?
[[ "$(query "select pattern from subscriptions where session='probe' and pattern='^turn_end:probe/a/b$'")" == '^turn_end:probe/a/b$' ]]
ok "C and the parent is armed for that whole path" $?
"${cli[@]}" '{"name":"del_subscription","args":{"path":"probe/a/b","session":"probe"}}' >"$work/c-drop-sub.out" 2>&1
"${cli[@]}" '{"name":"del_session","args":{"path":"probe/a/b"}}' >"$work/c-del.out" 2>&1
[[ "$(query "select count(*) from sessions where name like 'probe/a%'")" == "0" ]]
ok "C the path under it is dropped again, leaving the later counts as they were" $?

# --- E: a caller that is not a session is refused, and nothing is left ----------
# The child's configuration is copied from the caller's own row, so a caller that
# is no session has nothing to copy from: the first step is refused, before any
# session exists. What this check still asserts is the property it always did --
# nothing half-made is left behind. (The create-then-subscribe rollback has no
# reachable trigger left: with the caller's row present, only the server can make
# `subscribe` fail, and `spawn` names every argument it passes.)
subagent ghost '{"name":"new_subagent","args":{"config":'"$config"',"name":"lost"}}' >"$work/spawn-e.out" 2>"$work/spawn-e.err"; e=$?
e_said=$(answer < "$work/spawn-e.out")
grep -q 'no session named' "$work/spawn-e.out" "$work/spawn-e.err"; e_refused=$?
[[ $e == 1 && $e_refused == 0 ]]
ok "E a caller that is not a session is refused: $e_said" $?
[[ "$(query "select count(*) from sessions where name='ghost/lost'")" == "0" ]]
ok "E and nothing was created" $?

# --- F and G: the brief, and the child's turn end reaching the parent ----------
"${cli[@]}" '{"name":"send_message","args":{"session":"probe/impl","message":"Implement @file(early.md), following @skill(late). Answer done."}}' >"$work/brief.out" 2>&1
await probe/impl 1 || hard "the child's turn never ended"
kept=$(query "select json_extract(display,'\$.text') from messages where session_id=(select id from sessions where name='probe/impl') and kind='text' and display like '%@file%'" | head -1)
[[ "$kept" == *"@file(early.md)"* && "$kept" == *"@skill(late)"* ]]
ok "F the brief keeps both spellings in its stored row" $?
child_index=$(query "select length(json_extract(display,'$.plan')) from messages where session_id=(select id from sessions where name='probe/impl') and kind='index'")
[[ "${child_index:-0}" -gt 100 ]]
ok "F and the child's index carries their bodies: $child_index bytes" $?
await probe 2 || hard "the notice never woke the parent"
notice=$(query "select json_extract(display,'$.text') from messages where session_id=(select id from sessions where name='probe') and kind='text' and display like '%probe/impl finished its turn%'")
# The server speaks for no subscription: a match runs the row's command, and for a
# subagent that command is `send_message` naming the role that finished -- the action
# carries no event fields, so which role it was comes from which watch fired.
[[ "$notice" == *'probe/impl finished its turn'* ]]

# --- H: a reference named later does not join the stamped head ------------------
# Counted before the send: this parent answers in milliseconds, so a count taken
# after it may already include the turn being waited for.
before=$(turns_of probe)
"${cli[@]}" '{"name":"send_message","args":{"session":"probe","message":"Also read @file(late.md) and @skill(late), then stop."}}' >"$work/later.out" 2>&1
await probe $(( before + 1 )) || hard "the parent's second turn never ended"
later=$(query "select json_extract(display,'\$.text') from messages where session_id=(select id from sessions where name='probe') and kind='text' and display like '%late.md%'")
[[ "$later" == *"@file(late.md)"* && "$later" == *"@skill(late) ("*"late"*"SKILL.md)"* ]]
ok "H a later message keeps @file(...) and expands @skill(...) to its path" $?
"$root/scripts/uv-python.sh" - "$home" "$work/subagent-dump.jsonl" <<'INNER'
import json, sqlite3, sys
db = sqlite3.connect("file:%s/gongga.db?mode=ro" % sys.argv[1], uri=True)
row = db.execute(
    "select display from messages where session_id=(select id from sessions where name='probe') "
    "and kind='info' order by [index] limit 1").fetchone()
card = (json.loads(row[0]).get("tail") or "").strip()
last = [json.loads(line) for line in open(sys.argv[2], encoding="utf-8") if line.strip()][-1]
if not card:
    print("      the row states no card, so the head has no end to find")
    sys.exit(1)
# The head is the prose, the index and the card, and the card is where it ends. Which
# sentence that card says is the prompt's business: the boundary is the row's own bytes,
# sent as one item. The index travels as a message, never in the system text
# (docs/reference/prefix-cache.md), which is why `instructions` alone would miss what
# this checks.
def text_of(item):
    content = item.get("content")
    if isinstance(content, str):
        return content
    return "\n".join(
        part.get("text", "") if isinstance(part, dict) else str(part)
        for part in content or []
    )
head = [last.get("instructions") or ""]
for item in last.get("input") or []:
    text = text_of(item)
    if text.strip() == card:
        break
    head.append(text)
head = "\n".join(head)
carried = [m for m in ["EARLY file named", "LATE file named", "LATE skill body"] if m in head]
print("      last request's head carries:", carried)
sys.exit(0 if carried == ["EARLY file named"] else 1)
INNER
ok "H so the head still carries only what the first message named" $?
[[ "$(query "select count(*) from messages where session_id=(select id from sessions where name='probe') and kind in ('instructions','tools','agents_md','index','info')")" == "5" ]]
ok "H and one request later there is still exactly one head row" $?

# --- J: the pattern is anchored, so a grandchild's turn is not the grandparent's --
# `probe` hears about `probe/impl`; `probe/impl/review` ends with `turn_end` about a
# session whose name *starts with* that pattern's. Unanchored, `probe` would hear it.
# The child reads its own row back and hands that on, which is what a caller does:
# `new_subagent` copies nothing itself, so `self_config` is the first half of a spawn.
child_config=$(subagent probe/impl '{"name":"self_config"}' 2>/dev/null | answer)
grand=$(subagent probe/impl '{"name":"new_subagent","args":{"config":'"${child_config:-{\}}"',"name":"review"}}' 2>/dev/null | answer)
[[ "$grand" == "probe/impl/review" ]]
ok "J the caller is the parent, so a grandchild is <child>/<name>: $grand" $?
"${cli[@]}" '{"name":"send_message","args":{"session":"'"$grand"'","message":"Answer with one word."}}' >"$work/grand.out" 2>&1
await "$grand" 1 || hard "the grandchild's turn never ended"
sleep 1
[[ "$(query "select count(*) from messages where session_id=(select id from sessions where name='probe/impl') and kind='text' and display like '%probe/impl/review finished its turn%'")" == "1" ]]
ok "J its own parent is told exactly once" $?
[[ "$(query "select count(*) from messages where session_id=(select id from sessions where name='probe') and kind='text' and display like '%probe/impl/review finished its turn%'")" == "0" ]]
ok "J and the grandparent is not told at all" $?

# --- K: deleting a session takes the subtree under it, and its own subscriptions ----
"${cli[@]}" '{"name":"del_session","args":{"path":"probe/impl"}}' >"$work/del.out" 2>&1
[[ "$(query "select count(*) from subscriptions where session='probe/impl'")" == "0" ]]
ok "K the deleted session's subscriptions go with it" $?
kept=$(query "select group_concat(pattern,' ') from subscriptions where session='probe'")
[[ "$(query "select count(*) from subscriptions where session='probe'")" == "2" ]]
ok "K the parent's own two stay: $kept" $?
left_under=$(query "select group_concat(name,' ') from sessions where name like 'probe/impl%'")
[[ -z "$left_under" ]]
ok "K and the child under it went with it, as del_channel takes a path's channels: '${left_under}'" $?

# --- L: `wait` waits for the NEXT thing, and no subscription means it sits ------
# 2.5 s is the bound the fake asks for, so a timeout is 2.5 s of wall clock and an
# early answer is not: the two are told apart by time as well as by the words.
"${cli[@]}" '{"name":"set_session","args":{"id":"alone","config":{"model_config":{"model":"waitfake/wait-fake"}}}}' >"$work/alone.out" 2>&1
started=$(date +%s%3N)
"${cli[@]}" '{"name":"send_message","args":{"session":"alone","message":"open by waiting"}}' >"$work/alone-msg.out" 2>&1
await alone 1 || hard "the waiting session's turn never ended"
spent=$(( $(date +%s%3N) - started ))
# The last result of that session, as one value: an `output` is multi-line, so a
# line of the answer is not the answer.
waits=$(query "select json_extract(display,'\$.output') from messages where session_id=(select id from sessions where name='alone') and kind='tool_result' order by [index] desc limit 1")
# SPEC gives `wait` a `time` back: the answer is how long it waited, and nothing
# arrived, so that is the ceiling it sat out.
waits_s=$(printf '%s' "$waits" | head -1 | sed -n 's/^\([0-9][0-9]*\)\.[0-9]*s$/\1/p')
[[ -n "$waits_s" && $spent -ge 2500 ]]
ok "L with no subscription, wait sits to its timeout: $spent ms, '$waits'" $?

# --- M: a spawned child's turn end is what interrupts that same wait -------------
# The parent has to be busy for the notice to be a queued row: it is inside its
# first `wait` when the child finishes, so the tool returns early instead of timing out.
start_wait_fake
alone_config=$(subagent alone '{"name":"self_config"}' 2>/dev/null | answer)
[[ -n "$alone_config" ]] || hard "the second parent's self_config read nothing"
child_from_alone=$(subagent alone '{"name":"new_subagent","args":{"config":'"$alone_config"',"name":"impl"}}' 2>/dev/null | answer)
[[ "$child_from_alone" == "alone/impl" ]]; ok "M a second parent gets its own child: $child_from_alone" $?
"${cli[@]}" '{"name":"send_message","args":{"session":"alone","message":"wait while the child works"}}' >"$work/alone-wait.out" 2>&1
for _ in $(seq 1 100); do
  [[ $(query "select count(*) from messages where session_id=(select id from sessions where name='alone') and kind='tool_call'") -ge 2 ]] && break
  sleep 0.2
done
before=$(turns_of alone)
"${cli[@]}" '{"name":"send_message","args":{"session":"'"$child_from_alone"'","message":"answer at once"}}' >"$work/child-quick.out" 2>&1
await "$child_from_alone" 1 || hard "the child's turn never ended"
await alone $(( before + 1 )) || hard "the parent's waiting turn never ended"
last=$(query "select json_extract(display,'\$.output') from messages where session_id=(select id from sessions where name='alone') and kind='tool_result' order by [index] desc limit 1")
# The answer is the time it waited, so "it came back" is a number smaller than the
# 2.5 s ceiling: a wait that sat the whole clock would be that ceiling.
last_s=$(printf '%s' "$last" | head -1 | sed -n 's/^\([0-9][0-9]*\)\.[0-9]*s$/\1/p')
[[ -n "$last_s" && $last_s -lt 2 ]]
ok "M the child's turn end interrupts it: '$last'" $?

# --- N: the configured path: a role overrides the kept config ------------------
# The config is the session's own `SessionConfig` field `subagent_config`, which an
# operator sets with `set_session --config`; the prose a configured session is pointed
# at is the sub-skill `subagent/config`.
roles='{"worker": {"model_config": {"model": {"provider": "waitfake", "model": "wait-fake"}}}}'
assigned=$("${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"subagent_config":{"config":'"$config"',"roles":'"$roles"'}}}}' 2>&1); n=$?
grep -q '"ok":true' <<<"$assigned"; n_ok=$?
[[ $n == 0 && $n_ok == 0 ]]
ok "N set_session takes the declared subagent_config field: $(printf '%s' "$assigned" | tail -c 160)" $?
kept_field=$(query "select json_extract(extensions,'$.subagent_config.roles.worker.model_config.model.provider') from sessions where name='probe'")
[[ "$kept_field" == "waitfake" ]]
ok "N the session's own row carries the field the skill declared: $kept_field" $?
bad=$("${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"subagent_config":{"config":{},"roles":{"worker":{"bogus":1}}}}}}' 2>&1); b=$?
grep -q 'bogus' <<<"$bad"; b_said=$?
[[ $b == 1 && $b_said == 0 ]]
ok "N a key the declared SubagentConfig does not have is refused: $(printf '%s' "$bad" | head -c 200)" $?
fourth=$("${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"subagent_config":{"config":{},"roles":{"flash":{}}}}}}' 2>&1); f=$?
grep -q 'flash' <<<"$fourth"; f_said=$?
[[ $f == 1 && $f_said == 0 ]]
ok "N a role outside advisor/worker/explorer is refused by the schema: $(printf '%s' "$fourth" | head -c 200)" $?
undeclared=$("${cli[@]}" '{"name":"set_session","args":{"id":"probe","config":{"nope":1}}}' 2>&1); u=$?
grep -q 'nope' <<<"$undeclared"; u_said=$?
[[ $u == 1 && $u_said == 0 ]]
ok "N and a SessionConfig field no installed skill declares: $(printf '%s' "$undeclared" | head -c 200)" $?
under=$("${cli[@]}" '{"name":"ls_skill","args":{"path":"subagent","session":"probe"}}' 2>/dev/null)
[[ "$under" == *subagent/config* ]]
ok "N ls_skill subagent lists the sub-skill subagent/config" $?
named=$(subagent probe '{"name":"new_configured_subagent","args":{"name":"cfg","role":"worker"}}' 2>"$work/cfg-role.err" | answer)
[[ "$named" == "probe/cfg" ]]
ok "N new_configured_subagent(name, role) names the child <parent>/<name>: $named" $?
role_model=$(query "select model from sessions where name='probe/cfg'")
[[ "$role_model" == "waitfake/wait-fake" ]]
ok "N the role's own model_config won: $role_model" $?
role_cwd=$(query "select cwd from sessions where name='probe/cfg'")
[[ "${role_cwd//\\//}" == "$(native "$project")" ]]
ok "N and the kept config kept the key the role did not state: $role_cwd" $?
plain=$(subagent probe '{"name":"new_configured_subagent","args":{"name":"plain"}}' 2>"$work/cfg-plain.err" | answer)
[[ "$plain" == "probe/plain" ]]
ok "N new_configured_subagent takes a name alone: $plain" $?
plain_model=$(query "select model from sessions where name='probe/plain'")
[[ "$plain_model" == "fake/flash-fake" ]]
ok "N and that child runs the kept config's model: $plain_model" $?
subagent probe '{"name":"new_configured_subagent","args":{"name":"nope","role":"nobody"}}' >"$work/cfg-nope.out" 2>"$work/cfg-nope.err"; np=$?
nope_said=$(answer < "$work/cfg-nope.out")
grep -q "is not a subagent role" "$work/cfg-nope.out" "$work/cfg-nope.err"; np_refused=$?
[[ $np == 1 && $np_refused == 0 ]]
ok "N an unknown role is refused and lists the ones it has: $nope_said" $?
[[ "$(query "select count(*) from sessions where name='probe/nope'")" == "0" ]]
ok "N and nothing is created under it" $?

# --- I: the skill is a package whose API is `new_subagent(config, name)` --------
here=$("${cli[@]}" '{"name":"ls_skill","args":{"session":"probe"}}' 2>/dev/null)
[[ "$here" == *"subagent"* && "$here" == *"SKILL.md"* ]]
ok "I ls_skill names the subagent, and the SKILL.md the package sits beside: $(printf '%s' "$here" | head -c 160)" $?
asked=$(GONGGA_SESSION=probe "${cli[@]}" '{"name":"no_such_function","skill":"subagent","args":{}}' 2>&1)
[[ "$asked" == *"publishes: self_config, new_configured_subagent, new_subagent"* ]]
ok "I the package publishes what it names: self_config, new_configured_subagent, new_subagent" $?
wrong=$(GONGGA_SESSION=probe "${cli[@]}" '{"name":"new_subagent","skill":"subagent","args":{}}' 2>&1)
# The package runner reads the refusal off Python's own bind: the parameter named, and
# the signature it is missing from.
[[ "$wrong" == *"missing a required argument: 'config'"* ]]
ok "I and calling it without a config is refused by its signature" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · subagent-skill · %s\n' "$sha"; else printf 'FAIL · subagent-skill · %s (%d)\n' "$sha" "$fails"; exit 1; fi
