#!/usr/bin/env bash
# SPEC's `## Skill: Gongga`, on a real server with a fake provider: the one
# function the content in `ship/skills/gongga` publishes, and the two ways a
# caller reaches it.
#
#   E  the package publishes `ask`, and nothing else
#   F  `ask` names its caller and target, arms delivery, and returns; the answer reaches the caller
#   H  the contract as a process takes the same call on stdin
#
# What this file used to drive -- `new_session` through the skill, copying the caller's
# row column by column -- is gone: a skill function is not a server command any more,
# and `set_session` applies a config rather than inheriting one. Those behaviours belong
# to the command layer, and `cmd_selftest.sh` is where a command's own arguments are
# proved. So is the script form of `ask`: since every skill is a Python call there is no
# launcher to run, and the process form is the contract reading one JSON request on
# stdin -- which is what H checks.
#
# One server lifecycle, one fake endpoint, one temporary home. `--keep` leaves the
# home for a failing run; the default removes it.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# A path this machine opens: bash hands out `/c/...`, and a Windows program -- the
# server is one, and so is the Python the contract runs under -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/gongga-home"
project="$work/gongga-project"
log="$work/gongga.log"
skill="$root/ship/skills/gongga"
fails=0
# The label is built before the check, never inside it: a command substitution in
# the label would reset `$?` and every check would report itself as passed.
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
# A failed prerequisite stops the run: every check after it would read a state that
# never happened. It still says FAIL first, so the transcript names what broke.
hard() {
  printf '  FAIL %s\n' "$1" >&2
  [[ -n "${log:-}" && -f "$log" ]] && tail -20 "$log" >&2
  exit 1
}

[[ -x "$bin/gongga-server.exe" ]] || {
  echo "build first: cargo build -p gongga-server" >&2; exit 1; }
[[ -d "$skill" ]] || { echo "no skill at $skill" >&2; exit 1; }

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
# The servers that serve *this* home: the home is the identity, never the image
# name, because several builds and several worktrees answer to the same name.
serving_home() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
# The interpreters this home started: a command layer and a skill driver are
# children of this run, and they are told apart by the home in their line.
home_pythons() {
  local win posix
  win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='python.exe'\" | Where-Object { \$_.CommandLine -like '*$posix*' -or \$_.CommandLine -like '*$win*' } | ForEach-Object { \$_.ProcessId }" \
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
  for pid in $(serving_home) "$server_pid" $(home_pythons); do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  rm -f "$work/fake.pid"
  sleep 1
  [[ "${1:-}" == keep ]] && { echo "note: kept $home"; return; }
  rm -rf "$home" || echo "note: $home is still held" >&2
}
keep=""; [[ "${1:-}" == "--keep" ]] && keep=keep
trap 'cleanup "$keep"' EXIT

# A home a previous run's server still holds cannot be removed, and the run would
# then measure that old database with its `probe` rows. Stop instead of measuring it.
for pid in $(serving_home); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
rm -rf "$home" "$project" "$log" "$work/gongga-dump.jsonl"
[[ -f "$home/gongga.db" ]] && hard "a previous run still holds $home"

mkdir -p "$home" "$project"
# The content, from this checkout and not from the network: the home installs it
# at startup, and a test measures the content this branch carries.
export GONGGA_SHIP_URL="$(cygpath -m "$root/ship")"
# The remotes this server knows: none, so `--remote` names a machine it does not
# have and says so.
: > "$work/gongga-remotes.toml"
export GONGGA_REMOTES_CATALOG="$work/gongga-remotes.toml"
# The skill under test, installed the way a home installs it.
# The home reads its content from the checkout in the home: make it before the
# fixtures below are written into it.
[[ -d "$home/ship/.git" ]] || git clone -q "${GONGGA_SHIP_URL:-$root/ship}" "$home/ship"
# Upstream content may already speak a newer protocol than this build. This test
# measures the skill, not the protocol cutover, so keep the temporary checkout on
# the protocol the binary under test reads.
protocol=$(sed -n 's/^protocol = "\{0,1\}\([0-9][0-9]*\)"\{0,1\}$/\1/p' "$root/crates/server/ship.toml" | head -1)
[[ -n "$protocol" ]] || hard "this build publishes no content protocol"
sed -i "s/^protocol = .*/protocol = $protocol/" "$home/ship/ship.toml"
mkdir -p "$home/ship/skills"
cp "$root/ship/ship.toml" "$home/ship/ship.toml"
rm -rf "$home/ship/skills/gongga" "$home/ship/skills/harness-python"
cp -r "$skill" "$home/ship/skills/gongga"
cp -r "$root/ship/config/config.toml" "$home/config.toml" 2>/dev/null
[[ -f "$home/ship/skills/gongga/gongga_skill.py" && -f "$home/ship/skills/gongga/gongga.py" && ! -e "$home/ship/skills/harness-python" ]]
ok "the Gongga skill is the only Python runtime directory" $?

port=$(free_port); fake_port=$(free_port)
# What the skill's commands must find: this server, this home, this key.
export GONGGA_HOME="$home"
# `gongga-cli` first: the bundle `gongga` carries a window, and a window refuses
# client-side commands.
export PATH="$home/bin:$PATH"
# The command layer, named the way a native interpreter can start it: the home
# writes a POSIX shim and a `.cmd` beside it, and a native Python cannot exec the
# first one (WinError 193), so the second is the spelling that runs here.
export GONGGA_CLI="$home/bin/gongga-cli.cmd"

export FAKE_LLM_DUMP="$work/gongga-dump.jsonl"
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

cat > "$work/gongga-roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"
# The tiers this provider publishes: a session that names one is refused unless
# the roster declares it.
cache_ttl_secs = 60
cache_ttl_tiers = { short = 60, long = 3600 }

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
  # The levels this model takes, and the one it takes when nobody says: the
  # source session is given another level, so a copy that did not copy it would
  # land on the default and say so.
  reasoning_levels = ["low", "medium", "high"]
  reasoning_default = "medium"
TOML
export GONGGA_PROVIDERS_CATALOG="$work/gongga-roster.toml"
export FAKE_API_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http_endpoint" ]] || hard "the server published no HTTP endpoint"
export GONGGA_HTTP="$http_endpoint"
wait_tcp "${http_endpoint##*:}" || hard "the server never answered on $http_endpoint"
server_pid=$(tr -d '\r\n' < "$home/server.lock")
# The server installs the newest content whose protocol this build reads. Overlay
# this checkout's skill and Python runtime after that settle, then republish the
# catalog, so the test measures this branch even while upstream content is newer.
for _ in $(seq 1 150); do grep -q 'content: this home reads the checkout in place' "$log" && break; sleep 0.2; done
rm -rf "$home/ship/skills/gongga" "$home/ship/skills/self-control"
cp -r "$skill" "$home/ship/skills/gongga"
cp "$root/ship/skills/gongga/"*.py "$home/ship/skills/gongga/"
cp "$root/ship/config/config.toml" "$home/ship/config/config.toml"
cli=("$home/bin/gongga-cli.cmd" --home "$home" --server "$http_endpoint")
"${cli[@]}" '{"name":"update_skills","args":{}}' >/dev/null 2>&1 || hard "the overlaid skill catalog was not republished"
"${cli[@]}" '{"name":"update_config","args":{}}' >/dev/null 2>&1 || hard "the overlaid config was not republished"

# The row a copy has to reproduce, as the database keeps it: the model, the level
# it thinks at, the context share, the cache tier and its keepalive, the mode, the
# machine, and the directory it works in.
columns_of() {
  query "select model, thinking_effort, context_limit, cache_tier, cache_keepalive, mode, remote, cwd from sessions where name='$1'"
}
# What a session that was just made must not carry: a transcript, a pending row,
# a subscription.
empty_of() {
  query "select (select count(*) from messages where session_id=(select id from sessions where name='$1')), (select count(*) from pending_tasks where session='$1'), (select count(*) from subscriptions where session='$1')"
}
# The first line a call said, wherever it said it: a refusal is the answer, and
# the answer is on stdout or stderr depending on who wrote it.
first_line() { cat "$1" "$2" 2>/dev/null | grep -m1 . || true; }

# The project directory in the spelling a native server reads: the MSYS path is
# a different directory to it.
project_native=$(cygpath -m "$project")

# The session every copy starts from: a row with something in every column a copy
# has to reproduce, and a level the model does not take by default.
"${cli[@]}" '{"name":"set_session","args":{"id":"source","config":{"model_config":{"model":"fake/flash-fake","thinking":"high","ctx_limit":"20%","cache_tier":"short"},"workspace":{"cwd":"'"$project_native"'"},"dream":true}}}' >"$work/source.out" 2>&1
[[ "$(query "select count(*) from sessions where name='source'")" == "1" ]] \
  || hard "the source session was not made: $(tail -2 "$work/source.out")"
source_columns=$(columns_of source)
[[ -n "$source_columns" ]] || hard "the source session has no row"

# --- E: the package publishes the one function its description names -------------
# A server command is not a skill function: the native commands a session drives itself
# with are the command layer's (`gongga`'s own SKILL.md documents them), and this
# package adds the one convenience SPEC gives it.
GONGGA_SESSION=source "${cli[@]}" '{"name":"no_such_function","skill":"gongga","args":{}}' >"$work/e.out" 2>"$work/e.err"
e=$?
said=$(cat "$work/e.out" "$work/e.err")
e_label="the package publishes ask: exit $e, $(first_line "$work/e.out" "$work/e.err")"
[[ $e != 0 && "$said" == *"publishes: ask"* ]]
ok "$e_label" $?

# --- F: `ask` asks, waits and prints the answer ---------------------------------
"${cli[@]}" '{"name":"set_session","args":{"id":"mentor","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$project_native"'"}}}}' >"$work/mentor.out" 2>&1
# SPEC's `Cmd.args` is a dict end to end, and a function's arguments are its keyword
# arguments: the shared `session` names the caller, `target` names the asked session,
# and neither is a word list.
answer=$(env -u GONGGA_SESSION timeout -k 5 120 "${cli[@]}" '{"name":"ask","skill":"gongga","args":{"session":"source","target":"mentor","question":"What did I ask?"}}' 2>"$work/ask-f.err")
f=$?
printf '%s' "$answer" > "$work/ask-f.out"
f_label="ask arms delivery and returns: exit $f, $(first_line "$work/ask-f.out" "$work/ask-f.err")"
[[ $f == 0 && "$answer" == *"asked mentor"* && "$answer" == *"subscription"* ]]
ok "$f_label" $?
delivered=0
for _ in $(seq 1 100); do
  delivered=$(query "select count(*) from messages where session_id=(select id from sessions where name='source') and kind='text' and display like '%mentor ended a turn%' and display like '%hello from the fake%'")
  [[ "$delivered" -ge 1 ]] && break
  sleep 0.2
done
[[ "$delivered" -ge 1 ]]
ok "the mentor's answer reaches the caller through the subscription: $delivered" $?

# --- H: the contract as a process runs the same call ----------------------------
# One JSON request on stdin, the same two names: the skill has no argv form, so this
# is the whole of "run it without the command layer". The contract is the content's
# own `skills/gongga/gongga_skill.py`, which is what `GONGGA_SKILL_LIB` names: the home
# reads the contract in place, and the runner points that variable at it. A bare
# process has to be told, or the skill's client has nowhere to look for `gongga.py`.
answer=$(printf '{"skill": "%s", "function": "ask", "args": {"target": "mentor", "question": "What did I ask?"}}\n' "$(native "$home/ship/skills/gongga")" \
  | GONGGA_SESSION=source GONGGA_SKILL_LIB="$(native "$home/ship/skills/gongga")" timeout -k 5 120 "$root/scripts/uv-python.sh" "$home/ship/skills/gongga/gongga_skill.py" 2>"$work/ask-h.err")
h=$?
printf '%s' "$answer" > "$work/ask-h.out"
h_label="the contract as a process runs the same nonblocking ask: exit $h, $(first_line "$work/ask-h.out" "$work/ask-h.err")"
[[ $h == 0 && "$answer" == *"asked mentor"* && "$answer" == *"subscription"* ]]
ok "$h_label" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · gongga-skill · %s\n' "$sha"; else printf 'FAIL · gongga-skill · %s (%d)\n' "$sha" "$fails"; exit 1; fi
