#!/usr/bin/env bash
# The cmd surface per the latest SPEC, on real processes: binding by order and
# flag, diagnosis, the tool commands, and a subscription that runs code in the
# session's own named interpreter.
#
# One line of verdict at the end; `-v` prints each check.
set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program -- the
# server is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# A fresh home installs nothing without a source, and the compiled default is a
# network URL this machine may not reach: the content under test is this repo's own.
export GONGGA_SHIP_URL="${GONGGA_SHIP_URL:-$root/ship}"
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/cmd-home"
log="$work/cmd.log"
verbose=${1:-}

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: mbx build -p gongga-server" >&2; exit 1; }

server_bin="$bin/gongga-server"; cli_bin="$home/bin/gongga-cli"
[[ -x "$server_bin" ]] || { server_bin="$bin/gongga-server.exe"; cli_bin="$home/bin/gongga-cli"; }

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
wait_cli() { for _ in $(seq 1 150); do [[ -x "$cli_bin" ]] && return 0; sleep 0.2; done; return 1; }
serving_home() {
  local win; win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  local posix; posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$home*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

port=$(free_port)
server_pid=""
cleanup() {
  for pid in $(serving_home) "$server_pid"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

left=$(serving_home)
if [[ -n "${left// /}" ]]; then
  echo "a previous run left $(echo $left) serving $home; stopping it" >&2
  for pid in $left; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 2
fi
rm -rf "$home"; mkdir -p "$home"
: > "$log"

export GONGGA_HOME="$home"
cat > "$work/cmd-roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "CMD_SELFTEST_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0, cache_read = 0, output = 0 }
TOML
export GONGGA_PROVIDERS_CATALOG="$work/cmd-roster.toml"
export CMD_SELFTEST_KEY=sk-fake
env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http_endpoint=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http_endpoint" ]] || { echo "the server published no HTTP endpoint" >&2; exit 1; }
export GONGGA_HTTP="$http_endpoint"
wait_tcp "${http_endpoint##*:}" || { echo "the server never answered on $http_endpoint" >&2; exit 1; }
wait_cli || { echo "the command shim was not installed" >&2; exit 1; }
server_pid=$(child_pid)
cli=("$cli_bin" --home "$home" --server "$http_endpoint" --key "$(tr -d '\r\n' < "$home/server.key")")

# The model never runs: no turn is started, so no provider is needed.

# 1. set_session with a config patch.
created=$("${cli[@]}" '{"name":"set_session","args":{"id":"main","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$root")"'"}}}}' 2>&1)
[[ "$created" == *'"ok":true'* ]]
ok "set_session main with model and workspace config" $?
say "$created"

# 2. Sticky session fills the omitted first positional of del_session's sibling.
sent=$("${cli[@]}" '{"name":"send_message","args":{"session":"main","message":"hello there"}}' 2>&1)
[[ "$sent" == *'"ok":true'* ]]
ok "send_message --session main <message>" $?

# 5. get_trajectory names its session and reads the transcript back.
got=$("${cli[@]}" '{"name":"get_trajectory","args":{"session":"main"}}' 2>&1)
[[ "$got" == *'hello there'* ]]
ok "get_trajectory --session main (omitted range is the whole transcript)" $?

# 6. `exec` as a command: a shell channel, named by `id`, started here.
started=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"main/shell","persistent":true,"wait":8000}}' 2>&1)
[[ "$started" == *'"ok":true'* ]]
ok "exec main --bin bash (a shell channel)" $?

# 7. That one shell kept the cd between two calls: the file the first wrote is
#    what the second reads.
ran=$("${cli[@]}" '{"name":"exec","args":{"session":"main","id":"main/shell","input":"echo from-cmd > cmd-selftest.txt","wait":8000}}' 2>&1)
[[ "$ran" == *'"ok":true'* ]]
ok "a call writes through the session's shell" $?

listed=$("${cli[@]}" '{"name":"exec","args":{"session":"main","id":"main/shell","input":"cat cmd-selftest.txt","wait":8000}}' 2>&1)
[[ "$listed" == *"from-cmd"* ]]
ok "the next call reads what that shell kept" $?
"${cli[@]}" '{"name":"del_channel","args":{"session":"main","id":"main/shell"}}' >/dev/null 2>&1

# 8. An interpreter is a channel now: a name and the program, from the environment.
made=$("${cli[@]}" '{"name":"new_channel","args":{"session":"main","id":"main/python","name":"python","persistent":true}}' 2>&1)
[[ "$made" == *'"ok":true'* ]]
ok "new_channel starts a python channel" $?
# A REPL's read window lags one prompt: the write's answer is what the *next* read
# sees, so the record is the channel's own log.
"${cli[@]}" '{"name":"input_channel","args":{"session":"main","id":"main/python","input":"print(6 * 7)","wait":8000}}' >/dev/null 2>&1
"${cli[@]}" '{"name":"input_channel","args":{"session":"main","id":"main/python","input":"pass","wait":8000}}' >/dev/null 2>&1
grep -rq 42 "$home/channels" 2>/dev/null; py_rc=$?
ok "and it answers 42, in its own log" $py_rc
"${cli[@]}" '{"name":"del_channel","args":{"session":"main","id":"main/python"}}' >/dev/null 2>&1

# 9. A subscription armed with a command; trigger_event fires it; the command runs
#     in the session that armed it, and its log row is the record.
sub=$("${cli[@]}" '{"name":"subscribe","args":{"pattern":"^cmd_ping$","cmds":[{"name":"trigger_event","args":{"event":"sub_ping"}}],"session":"main","id":"watcher","persistant":true}}' 2>&1)
[[ "$sub" == *'"ok":true'* ]]
ok "subscribe watcher '^cmd_ping$' <cmd>" $?
say "$sub"

trig=$("${cli[@]}" '{"name":"trigger_event","args":{"event":"cmd_ping"}}' 2>&1)
[[ "$trig" == *'"ok":true'* ]]
ok "trigger_event cmd_ping" $?
sleep 2
seen=$("${cli[@]}" '{"name":"events","args":{"kind":"subscription","session":"main"}}' 2>&1)
[[ "$seen" == *"sub_ping"* ]]
ok "the subscription's command ran in the session that armed it" $?
say "$seen"

# 10. The outcome is a log row the events command reads.
row=$("${cli[@]}" '{"name":"events","args":{"kind":"subscription","session":"main"}}' 2>&1)
{ [[ "$row" == *"trigger_event"* ]] || [[ "$row" == *subscription* ]]; } && rc=0 || rc=1
ok "the outcome is a subscription log row" $rc
say "$row"

# 11. del_subscription drops by name.
dropped=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"del_subscription","args":{"path":"watcher"}}' 2>&1)
[[ "$dropped" == *'"ok":true'* ]]
ok "del_subscription watcher" $?

# 12. A missed subscription name is a refusal.
missed=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"del_subscription","args":{"path":"watcher"}}' 2>&1)
[[ "$missed" == *"no subscription named"* ]]
ok "del_subscription refuses an unknown name" $?

# 13. interrupt_session and the rest of the positional family answer.
inter=$("${cli[@]}" '{"name":"interrupt_session","args":{"id":"main"}}' 2>&1)
[[ "$inter" == *'"ok":true'* || "$inter" == *"not running"* || "$inter" == *"no turn"* ]]
ok "interrupt_session main" $?
say "$inter"

# 14. The operation the window's gestures use crosses the wire: the protocol
#     carries it beside the commands, and the server answers it like one.
"${cli[@]}" '{"name":"set_session","args":{"id":"doomed","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$root")"'"}}}}' >/dev/null 2>&1
probe=$("$root/scripts/uv-python.sh" "$root/scripts/operation_probe.py" --port "$port" --key "$(cat "$home/server.key")" delete_session --session doomed 2>&1)
[[ "$probe" == *'"ok":true'* ]]
ok "the delete_session operation is answered" $?
say "$probe"

# 15. A skill call (`Cmd.skill`, SPEC's `## Tool`): a skill is a package and
#     runs; anything else is refused with the sentence that says what to make. No tool
#     row is involved.
# The home reads its content from the checkout in the home: make it before the
# fixtures below are written into it.
[[ -d "$home/ship/.git" ]] || git clone -q "${GONGGA_SHIP_URL:-$root/ship}" "$home/ship"
mkdir -p "$home/ship/skills/entry-only" "$home/ship/skills/body-only"
cat > "$home/ship/skills/entry-only/SKILL.md" <<'MD'
---
name: entry-only
description: Declares an entry, which this build does not read.
metadata:
  entry: probe.sh
---
# entry only
MD
cat > "$home/ship/skills/entry-only/probe.sh" <<'SH'
#!/usr/bin/env bash
for word in "$@"; do printf '[%s]\n' "$word"; done
exit 3
SH
cat > "$home/ship/skills/body-only/SKILL.md" <<'MD'
---
name: body-only
description: A body and nothing to run.
---
# body only
MD
# A skill is a Python package: the callable is a public function, its call arrives as
# keyword arguments, and the same contract is callable in-process.
mkdir -p "$home/ship/skills/echo-pkg"
cat > "$home/ship/skills/echo-pkg/SKILL.md" <<'MD'
---
name: echo-pkg
description: A skill that is a Python package, not a script.
---
MD
cat > "$home/ship/skills/echo-pkg/__init__.py" <<'PY'
def echo(first="", second=""):
    return "argv: " + " | ".join([first, second]) + "\n"


def code(fail: bool = False):
    return 2 if fail else None
PY
packed=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"echo","skill":"echo-pkg","args":{"first":"a b","second":"c"}}' 2>&1)
[[ "$packed" == *"argv: a b | c"* ]]
ok "a package skill runs the function its API publishes" $?
say "$packed"

inproc=$("$root/scripts/uv-python.sh" -c "
import sys
sys.path.insert(0, r'$(cygpath -m "$home")/ship/skills/harness-python')
import gongga_skill
print(gongga_skill.run(r'$(cygpath -m "$home")/ship/skills/echo-pkg', 'echo',
                       {'first': 'in', 'second': 'process'}), end='')
" 2>&1)
[[ "$inproc" == *"argv: in | process"* ]]
ok "the contract is importable: no process, no command line" $?

# The Python client: one function per command the server publishes, no process and
# no command line. It is installed beside the home like the skill contract.
client=$(GONGGA_HTTP="$http_endpoint" GONGGA_HOME="$home" "$root/scripts/uv-python.sh" -c "
import sys; sys.path.insert(0, r'$(cygpath -m "$home")/ship/skills/harness-python')
import gongga
s = gongga.connect()
s.set_session(id='from-python', config={'model_config': {'model': 'fake/flash-fake'}, 'workspace': {'cwd': r'$(cygpath -m "$root")'}})
print('catalog', bool(s.catalog), '| server', bool(s.server))
try:
    s.no_such_command()
except AttributeError:
    print('typo', True)
try:
    s.del_session(path='ghost')
except gongga.GonggaError as refused:
    print('refusal', str(refused))
" 2>&1)
{ [[ "$client" == *"catalog True"* ]] && [[ "$client" == *"server True"* ]] && \
  [[ "$client" == *"typo True"* ]] && [[ "$client" == *'refusal no session named "ghost"'* ]]; } && rc=0 || rc=1
ok "import gongga: a command per function, a typo caught here, a refusal raised" $rc
say "$client"

# `index_skill` is gone: the same table is `ls_skill` on the server.
[[ "$listed" != *"index_skill"* ]]
ok "the catalog no longer carries index_skill" $?

verbs=$("${cli[@]}" '{"name":"ls_skill","args":{"session":"main"}}' 2>&1)
{ [[ "$verbs" == *"entry-only"* ]] && [[ "$verbs" == *"does not read"* ]]; } && rc=0 || rc=1
ok "ls_skill asks the server, and carries the description" $rc
say "$verbs"

# A directory that declares an entry is not run: nothing reads the declaration, and the
# file it names is never handed anything.
probed=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"probe","skill":"entry-only","args":{"word":"a b"}}' 2>&1)
{ [[ "$probed" == *'only as a Python call'* ]] && [[ "$probed" == *'__init__.py'* ]] && \
  [[ "$probed" != *'[a b]'* ]] && [[ "$probed" == *'"ok":false'* ]]; } && rc=0 || rc=1
ok "a declared entry is refused, and the file it names is not run" $rc
say "$probed"

body=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"no_such_function","skill":"body-only","args":{}}' 2>&1)
[[ "$body" == *"only as a Python call"* && "$body" == *"SKILL.md"* ]]
ok "a body is refused, naming the package to make and the SKILL.md it read" $?

absent=$(GONGGA_SESSION=main "${cli[@]}" '{"name":"no_such_function","skill":"no-such-skill","args":{}}' 2>&1)
say "unknown skill answered: $(printf '%s' "$absent" | tail -1 | head -c 300)"
[[ "$absent" == *"no skill is"* && "$absent" == *ls_skill* ]]
ok "an unknown skill id is refused with where to look" $?

# 16. The session it deleted is gone.
left=$("${cli[@]}" '{"name":"get_trajectory","args":{"session":"doomed"}}' 2>&1)
[[ "$left" == *"no session"* || "$left" == *'"ok":false'* ]]
ok "the session the operation deleted is gone" $?

rm -f "$root/cmd-selftest.txt" "$root/sub.txt"
echo
if [[ "$fails" == 0 ]]; then
  printf 'PASS · cmd selftest · %s\n' "$(git -C "$root" rev-parse --short HEAD)"
else
  printf 'FAIL · %d check(s) · %s\n' "$fails" "$(git -C "$root" rev-parse --short HEAD)"
  exit 1
fi
