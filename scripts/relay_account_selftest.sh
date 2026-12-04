#!/usr/bin/env bash
# The account a home names, as the identity the relay itself runs under.
#
# A relay that logged its own program on through seclogon was cut at the logon
# call's own command line: 1023 characters, measured 2026-12-03/04 (payload 931
# + the call's own 92 = 1023 starts, 1024 answers ERROR_INVALID_PARAMETER), and
# a long `powershell -Command` fell off it. The server now logs the *relay* on
# -- its own few words, ~100 characters -- and the relay starts the program with
# plain `std::process::Command`, whose line is 32767.
#
# Five scenes on a real server in a temporary home, the account's password
# copied into that home (the real one is only read for the copy, and its bytes
# never appear in any output this script prints). The home's `[exec]` is
# appended to the content's own config -- the same edit the real home carries
# -- between a first start that brings the content in and a second that reads
# the edit:
#
#   1. a short one-shot channel starts, runs and answers as the account;
#   2. a command line past the cliff (~2000 characters) starts and answers --
#      the claim this change is for, with the real line measured off the real
#      process;
#   3. `kill` ends two programs -- one that exits on the closed stdin itself
#      (the eof race the terminate can lose), one that never reads it -- and
#      the relay lives to write the exit it ended with;
#   4. `status` is written in place: the file whole while the channel runs,
#      no `status.writing` beside it -- a rename needs the delete right the
#      account does not have;
#   5. the relay's own death reaps the program, by the job it armed with the
#      handle the logon handed back.
#
# Then the modes, each judged on a probe under the real `~` -- the one tree the
# rule is about, which the temporary home outside it cannot speak for:
#
#   6. `no-del-home` writes the probe and cannot delete it;
#   7. `all`, whose `[exec.all]` table arrives as an edit to the config of the
#      running server, deletes it -- the refusal before the edit and the delete
#      after it are the same process (skipped unless that account and password
#      are on this machine);
#   8. `read` reads it, cannot write it, writes its own channel's directory, and
#      runs the `gongga_cli` route (skipped unless `[exec.read]`'s account and
#      password are on this machine);
#   9. the ladder: a session tightens its own mode, may not widen it and may not
#      create a looser child, and the operator may do both.
#
# A machine missing an account, its password, or the ACL the mode names prints
# `skip` for that scene and never a green one: an unmeasured mode is not a
# passing one.
#
# The old `GONGGA_EXEC_USER`/`GONGGA_EXEC_PASSWORD_FILE` variables are dead
# letters now; they are left in the environment on purpose, so a run that
# passes is a run that does not owe them anything.
#
# One line of verdict at the end; `-v` keeps the scratch and prints every
# answer.
set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program --
# the server is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${GONGGA_BIN:-$root/target/debug}"
work="$root/.dev/selftest/relay-account-$$"
home="$work/home"
log="$work/server.log"
# A probe under the real `~`, made by this user and cleaned up here: it is the
# tree the account rule is about, and the temporary home sits outside it.
probe=""
verbose=${1:-}
began=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
skips=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
skip() { printf '  skip %s\n' "$1"; skips=$((skips + 1)); }
has() { [[ "$1" == *"$2"* ]]; }

server_bin="$bin/gongga-server"
[[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
[[ -x "$server_bin" ]] || { echo "build first: mbx build -p gongga-server" >&2; exit 1; }

# The account a home names, and where its password lives. The file is copied
# into the temporary home -- the server under test never touches the real one.
account="${GONGGA_ACCOUNT:-gongga-agent}"
password_source="${GONGGA_EXEC_PASSWORD_FILE:-$(native "$HOME")/.gongga/exec/password}"
[[ -r "$password_source" ]] || {
  echo "no readable password file at $password_source; this machine has no account to test" >&2
  exit 1
}

# The other two modes are other accounts. A machine that has not been given one
# (or its password) runs the scenes that do not need it and prints the rest as
# skips.
account_all="${GONGGA_ACCOUNT_ALL:-gongga-agent-all}"
account_read="${GONGGA_ACCOUNT_READ:-gongga-agent-ro}"
password_all_source="${GONGGA_EXEC_PASSWORD_ALL:-$(native "$HOME")/.gongga/exec/password-all}"
password_read_source="${GONGGA_EXEC_PASSWORD_READ:-$(native "$HOME")/.gongga/exec/password-ro}"
have_account() { net user "$1" >/dev/null 2>&1; }
have_all=0
have_read=0
[[ -r "$password_all_source" ]] && have_account "$account_all" && have_all=1
[[ -r "$password_read_source" ]] && have_account "$account_read" && have_read=1

free_port() {
  python -c 'import socket
s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'
}
# The server speaks UDP: a TCP dial would never answer, so readiness is the line it
# logs when the socket is up.
wait_listening() {
  for _ in $(seq 1 300); do
    grep -q "listening (UDP) local=127.0.0.1:$1" "$log" && return 0
    sleep 0.2
  done
  return 1
}
child_pid() { tr -d '\r\n' < "$home/server.lock" 2>/dev/null; }
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
wait_gone() { # $1 = pid
  [[ -n "$1" ]] || return 1
  for _ in $(seq 1 100); do alive "$1" || return 0; sleep 0.1; done
  return 1
}

# What a run leaves behind, so the cleanup ends things by the ids it was told
# at creation -- or by a query bounded to this run's own home, never a sweep.
# The servers are found by name *and* the home's path: a kill of the supervised
# child alone is answered by a restart from its supervisor, so every process
# the home names is ended, supervisor first.
server_pids() {
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like \"*$(basename "$work")*\" } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
relay_pids() {
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-relay.exe'\" | Where-Object { \$_.CommandLine -like '*--relay $(native "$home")*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
program_pids() {
  for status in "$home"/channels/*/status; do
    [[ -f "$status" ]] || continue
    python -c 'import json,sys
try: print(json.load(open(sys.argv[1]))["pid"])
except Exception: pass' "$status" 2>/dev/null
  done
}
cleanup() {
  # The probe is this user's own directory under `~`; it is removed even when
  # `-v` keeps the scratch.
  [[ -n "$probe" ]] && rm -rf "$probe" 2>/dev/null
  for pid in $(server_pids); do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  for pid in $(relay_pids) $(program_pids) "$server_pid" "$fake_pid"; do
    alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1
  done
  sleep 1
  [[ "$verbose" == "-v" ]] && return 0
  rm -rf "$work" 2>/dev/null || echo "note: $work is still held by a process" >&2
}
trap cleanup EXIT

# The home under test needs the ship content; a checkout beside this repository
# is offline where one exists, and the compiled URL is the fallback. A checkout
# that is a submodule carries its `.git` as a file, so both spellings count.
if [[ -z "${GONGGA_SHIP_URL:-}" ]]; then
  for beside in "$root/ship" "$root/../ship" "$root/../../ship"; do
    [[ -d "$beside/.git" || -f "$beside/.git" ]] && export GONGGA_SHIP_URL="$(native "$beside")" && break
  done
fi

rm -rf "$work"; mkdir -p "$work" "$home/exec"
cp "$password_source" "$home/exec/password"
[[ "$have_all" == 1 ]] && cp "$password_all_source" "$home/exec/password-all"
[[ "$have_read" == 1 ]] && cp "$password_read_source" "$home/exec/password-ro"
: > "$log"

port=$(free_port)
fake_port=$(free_port)
server_pid=""
fake_pid=""

# A channel that ends is news to its session, and news starts a turn: the turn
# needs a model that answers, or the retries end the server and the run means
# nothing.
export FAKE_LLM_DUMP="$work/fake-dump.log"
python -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/fake.pid" 2>/dev/null)
for _ in $(seq 1 100); do
  python -c 'import socket,sys
s=socket.socket();s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$fake_port" && break
  sleep 0.2
done

cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "RELAY_ACCOUNT_SELFTEST_KEY"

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
export GONGGA_PROVIDERS_CATALOG="$work/roster.toml"
export RELAY_ACCOUNT_SELFTEST_KEY=sk-fake

# The home's `[exec]` is an edit to the content's own config, which is the one
# file a home reads. The first start brings the content in; the second reads
# the edit -- the same two steps the real home took.
start_server() { # $1 = port
  rm -f "$home/server.lock"
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
      -u GONGGA_API_KEY_ENV -u GONGGA_SESSION \
      "$server_bin" --home "$home" --bind "127.0.0.1:$1" \
      --log info >>"$log" 2>&1 &
  for _ in $(seq 1 400); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
  server_pid=$(child_pid)
  wait_listening "$1"
}

start_server "$port" || { echo "the server never listened on 127.0.0.1:$port; its log is in $log" >&2; exit 1; }

# The content is in: end this start before the home is edited under it.
# `cancel` is the clean stop -- a killed child is a crash its supervisor
# answers with a restart, and the home would stay taken.
cli=("$home/bin/gongga-cli" --home "$home" --server "127.0.0.1:$port")
"${cli[@]}" '{"name":"cancel","args":{}}' >/dev/null 2>&1
wait_gone "$server_pid" || { echo "the first server start would not end cleanly; its log is in $log" >&2; exit 1; }
printf '\n[exec]\nuser = "%s"\npassword_file = "exec/password"\n' "$account" \
  >> "$home/ship/config/config.toml"

port=$(free_port)
start_server "$port" || { echo "the server never listened on 127.0.0.1:$port after the [exec] edit; its log is in $log" >&2; exit 1; }

cli=("$home/bin/gongga-cli" --home "$home" --server "127.0.0.1:$port")

# One field of an answer, written with no trailing newline: Python on Windows ends a
# `print` with `\r\n`, and `$( )` strips only the `\n` -- which leaves a `\r` that makes
# every comparison fail against the text it looks like.
field() {
  python -c 'import json,sys
text, key = sys.argv[1], sys.argv[2]
value = ""
for line in text.splitlines():
    if "cmd_result" not in line:
        continue
    message = json.loads(line)["v"]["event"].get("message", "")
    try:
        value = json.loads(message).get(key, "")
    except Exception:
        value = ""
    break
sys.stdout.write(str(value))' "$1" "$2"
}

# One row of a `ls_channel` answer: the field of the row whose id matches.
row() { # $1 = the answer, $2 = id, $3 = field
  python -c 'import json,sys
value = ""
for line in sys.argv[1].splitlines():
    if "cmd_result" not in line:
        continue
    try:
        message = json.loads(line)["v"]["event"].get("message", "")
        for one in json.loads(message):
            if one.get("id") == sys.argv[2]:
                value = str(one.get(sys.argv[3], ""))
    except Exception:
        pass
    break
sys.stdout.write(value)' "$1" "$2" "$3"
}

# One channel's own relay, by the directory it was told to hold -- the process
# table answered the same way the server's launch did, and a query bounded to
# this run's directory is never a sweep.
relay_of() { # $1 = the channel directory, as the row spells it
  [[ -n "$1" ]] || return 0
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-relay.exe'\" | Where-Object { \$_.CommandLine -like '*--relay $1*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

# How long the program's own command line really is, read off the real process.
line_len() { # $1 = pid
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter \"ProcessId=$1\").CommandLine.Length" \
    2>/dev/null | tr -d '\r'
}

# The process's owner, read the way a standard user can.
owner_of() { # $1 = pid
  powershell -NoProfile -Command \
    "\$o = Invoke-CimMethod -InputObject (Get-CimInstance Win32_Process -Filter \"ProcessId=$1\") -MethodName GetOwner; \"\$(\$o.Domain)\\\$(\$o.User)\"" \
    2>/dev/null | tr -d '\r'
}

setup=$("${cli[@]}" '{"name":"set_session","args":{"id":"main","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}}}}' 2>&1)
say "$setup"
ok "set_session speaks the config shape" "$(has "$setup" '"ok":true' && echo 0 || echo 1)"

# 1. The sanity: a short one-shot channel, started by the relay the server
#    logged on, runs the program under the account and answers with its exit.
who=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"who","args":["-c","whoami"],"wait":8000}}' 2>&1)
say "$who"
say "parsed: exit=[$(field "$who" exit)] output=[$(field "$who" output)]"
ok "a short command runs as the account" \
  "$([[ "$(field "$who" output)" == *"$account"* ]] && echo 0 || echo 1)"
ok "and its own exit is the answer's" "$([[ "$(field "$who" exit)" == 0 ]] && echo 0 || echo 1)"

# 2. The cliff: a command line past 1023 characters, which the logon call
#    answered with ERROR_INVALID_PARAMETER, and plain `CreateProcessW` takes
#    in stride. `powershell -Command` is the shape that fell off it first, and
#    a native program is one whose real command line the process table will
#    still say -- MSYS bash blanks its own.
long_call=$(python -c 'import json,sys
script = "Write-Output long-line-ok; Start-Sleep -Seconds 8; #" + "A" * 1950
sys.stdout.write(json.dumps({"name": "exec", "args": {"session": "main", "bin": "powershell", "id": "long-line", "args": ["-NoProfile", "-Command", script], "wait": 6000}}))')
long=$("${cli[@]}" "$long_call" 2>&1)
say "parsed: exit=[$(field "$long" exit)] output=[$(field "$long" output)]"
# A call whose wait ran out answers empty and leaves the window unread -- the
# next read takes what the program has said by then.
more=$("${cli[@]}" '{"name":"exec","args":{"session":"main","id":"long-line","wait":0}}' 2>&1)
say "parsed: output=[$(field "$more" output)]"
ok "a command line past the 1023 cliff starts and answers" \
  "$([[ "$(field "$more" output)" == *long-line-ok* ]] && echo 0 || echo 1)"
listed=$("${cli[@]}" '{"name":"ls_channel","args":{"session":"main","path":""}}' 2>&1)
long_pid=$(row "$listed" long-line pid)
long_len=$(line_len "$long_pid")
say "the real command line of pid $long_pid is $long_len characters"
ok "the real line is longer than 1023" \
  "$(python -c 'import sys; print(0 if int(sys.argv[1] or 0) > 1023 else 1)' "$long_len")"
ended=$("${cli[@]}" '{"name":"del_channel","args":{"session":"main","id":"long-line"}}' 2>&1)
ok "the long-line channel ends on ask" "$(has "$ended" 'ended channel' && echo 0 || echo 1)"

# 3. `kill` ends two programs, and the relay lives to write the exit it ended
#    with. The first is the eof race: a non-interactive bash ends itself on the
#    stdin a `kill` closes first, so the terminate lands on a process that may
#    already be gone -- answered, not fatal, which is the guard std's
#    `Child::kill` carries.
shelled=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"eof-race","args":["--norc","--noprofile"],"wait":600}}' 2>&1)
listed=$("${cli[@]}" '{"name":"ls_channel","args":{"session":"main","path":""}}' 2>&1)
eof_pid=$(row "$listed" eof-race pid)
ok "the account's non-interactive bash started" "$([[ -n "$eof_pid" ]] && echo 0 || echo 1)"
ended=$("${cli[@]}" '{"name":"del_channel","args":{"session":"main","id":"eof-race"}}' 2>&1)
ok "a kill that raced the program's own exit still ends the channel" \
  "$(has "$ended" 'ended channel' && echo 0 || echo 1)"

#    The second never reads its stdin: the kill is a real terminate, and the
#    exit the relay writes is the terminate's own.
pung=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"ping","id":"killer","args":["-n","60","127.0.0.1"],"wait":600}}' 2>&1)
listed=$("${cli[@]}" '{"name":"ls_channel","args":{"session":"main","path":""}}' 2>&1)
pinger=$(row "$listed" killer pid)
ping_dir=$(row "$listed" killer dir)
ping_relay=$(relay_of "$ping_dir")
alive "$pinger"
ok "a program that ignores its stdin runs as the account" $?
say "ping pid=$pinger dir=$ping_dir relay=$ping_relay"
ended=$("${cli[@]}" '{"name":"del_channel","args":{"session":"main","id":"killer"}}' 2>&1)
say "$ended"
ok "del_channel ends it, with the relay alive to write the exit" \
  "$(has "$ended" 'ended channel' && echo 0 || echo 1)"
wait_gone "$pinger"
ok "the program is gone" $?
wait_gone "$ping_relay"
ok "the relay wrote the exit and then ended" $?

# 4. `status` written in place: the file is whole while the channel runs, with
#    no `status.writing` beside it -- the rename it once used needs the delete
#    right, and the account has none.
armed=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"armed","args":["-c","sleep 30"],"wait":600}}' 2>&1)
listed=$("${cli[@]}" '{"name":"ls_channel","args":{"session":"main","path":""}}' 2>&1)
armed_pid=$(row "$listed" armed pid)
armed_dir=$(row "$listed" armed dir)
ok "the account's bash is running" "$([[ -n "$armed_pid" ]] && echo 0 || echo 1)"
inplace=$(python -c 'import json,sys
try: print(json.load(open(sys.argv[1] + "/status"))["pid"])
except Exception: pass' "$armed_dir" 2>/dev/null)
ok "the server's pid came from a status written in place" \
  "$([[ -n "$inplace" && "$inplace" == "$armed_pid" ]] && echo 0 || echo 1)"
ok "no rename half-file is left beside it" "$([[ ! -e "$armed_dir/status.writing" ]] && echo 0 || echo 1)"

# 5. The relay's own death reaps the program it armed: the job the relay holds
#    by the logon's handle is what a `kill` of the relay takes the program with.
armed_relay=$(relay_of "$armed_dir")
ok "the relay is running the account" \
  "$([[ -n "$armed_relay" ]] && [[ "$(owner_of "$armed_relay")" == *"$account"* ]] && echo 0 || echo 1)"
say "armed pid=$armed_pid relay=$armed_relay owner=[$(owner_of "$armed_relay")]"
alive "$armed_relay" && taskkill //PID "$armed_relay" //F >/dev/null 2>&1
wait_gone "$armed_pid"
ok "the relay's death reaped the program" $?

# A probe under the real `~`: the tree the account rules are about, which the
# temporary home outside it cannot speak for. This user makes it, and every
# scene that needs it puts the file back.
probe="$(native "$HOME")/.gongga-mode-selftest-$$"
rm -rf "$probe"; mkdir -p "$probe"; printf 'probe\n' > "$probe/file"

# 6. no-del-home: the account writes under `~` and may not delete what it wrote.
wrote=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"home-write","args":["-c","printf x >> '"$probe"'/file && echo wrote"],"wait":8000}}' 2>&1)
say "$wrote"
ok "no-del-home writes a file under ~" \
  "$(has "$(field "$wrote" output)" wrote && echo 0 || echo 1)"
denied=$("${cli[@]}" '{"name":"exec","args":{"session":"main","bin":"bash","id":"home-rm","args":["-c","rm '"$probe"'/file && echo removed"],"wait":8000}}' 2>&1)
say "$denied"
ok "no-del-home cannot delete it, and the file is still there" \
  "$([[ "$(field "$denied" exit)" != 0 && -f "$probe/file" ]] && has "$(field "$denied" output)" denied && echo 0 || echo 1)"

# 7. `all` and `read` arrive as an edit to the config the running server follows:
#    SPEC's "ALL Config File Must Be Live Tracked" is what makes the next start
#    see them. Before the edit an `all` channel is refused, with the server that
#    has been up since scene 1 -- so the table is not one this run started with.
if [[ "$have_all" == 0 ]]; then
  skip "mode all: no account $account_all with a readable $password_all_source"
else
  made=$("${cli[@]}" '{"name":"set_session","args":{"id":"allmode","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}},"mode":"all"}}' 2>&1)
  say "$made"
  ok "the operator creates a session in mode all" "$(has "$made" '"ok":true' && echo 0 || echo 1)"
  early=$("${cli[@]}" '{"name":"exec","args":{"session":"allmode","bin":"bash","id":"all-early","args":["-c","rm '"$probe"'/file && echo removed"],"wait":8000}}' 2>&1)
  say "$early"
  ok "before the edit, mode all names no account" \
    "$(has "$early" 'names no account' && echo 0 || echo 1)"
fi

# The edit itself, made under the server that is already running.
[[ "$have_all" == 1 ]] && printf '\n[exec.all]\nuser = "%s"\npassword_file = "exec/password-all"\n' "$account_all" \
  >> "$home/ship/config/config.toml"
[[ "$have_read" == 1 ]] && printf '\n[exec.read]\nuser = "%s"\npassword_file = "exec/password-ro"\n' "$account_read" \
  >> "$home/ship/config/config.toml"

if [[ "$have_all" == 0 ]]; then
  :
else
  printf 'probe\n' > "$probe/file"
  gone=$("${cli[@]}" '{"name":"exec","args":{"session":"allmode","bin":"bash","id":"all-rm","args":["-c","rm '"$probe"'/file && echo removed"],"wait":8000}}' 2>&1)
  say "$gone"
  ok "after the edit, mode all deletes under ~ with no restart" \
    "$([[ "$(field "$gone" exit)" == 0 && ! -e "$probe/file" ]] && echo 0 || echo 1)"
fi

# 8. read: the file is readable and not writable; the channel's own directory is
#    the one writable face, and the `gongga_cli` route still runs beside the home.
if [[ "$have_read" == 0 ]]; then
  skip "mode read: no account $account_read with a readable $password_read_source"
else
  printf 'probe\n' > "$probe/file"
  made=$("${cli[@]}" '{"name":"set_session","args":{"id":"readmode","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}},"mode":"read"}}' 2>&1)
  say "$made"
  ok "the operator creates a session in mode read" "$(has "$made" '"ok":true' && echo 0 || echo 1)"
  read_out=$("${cli[@]}" '{"name":"exec","args":{"session":"readmode","bin":"bash","id":"read-cat","args":["-c","cat '"$probe"'/file"],"wait":8000}}' 2>&1)
  say "$read_out"
  ok "mode read reads under ~" \
    "$([[ "$(field "$read_out" exit)" == 0 && "$(field "$read_out" output)" == *probe* ]] && echo 0 || echo 1)"
  write_out=$("${cli[@]}" '{"name":"exec","args":{"session":"readmode","bin":"bash","id":"read-write","args":["-c","printf nope >> '"$probe"'/file && echo wrote"],"wait":8000}}' 2>&1)
  say "$write_out"
  ok "mode read cannot write under ~, and the file is unchanged" \
    "$([[ "$(field "$write_out" exit)" != 0 && "$(field "$write_out" output)" != *wrote* ]] && has "$(field "$write_out" output)" denied && echo 0 || echo 1)"
  held=$("${cli[@]}" '{"name":"exec","args":{"session":"readmode","bin":"ping","id":"read-hold","args":["-n","60","127.0.0.1"],"wait":600}}' 2>&1)
  listed=$("${cli[@]}" '{"name":"ls_channel","args":{"session":"readmode","path":""}}' 2>&1)
  rdir=$(row "$listed" read-hold dir)
  ok "the read account holds a running channel" "$([[ -n "$rdir" ]] && echo 0 || echo 1)"
  # The argv is JSON, so the row's Windows path goes in with slashes: a backslash
  # would be an escape and the call would be refused before it ran.
  rdir_native=""
  [[ -n "$rdir" ]] && rdir_native=$(native "$rdir")
  own=$("${cli[@]}" '{"name":"exec","args":{"session":"readmode","bin":"bash","id":"read-own","args":["-c","printf own > '"$rdir_native"'/own && cat '"$rdir_native"'/own"],"wait":8000}}' 2>&1)
  say "$own"
  ok "mode read writes its own channel directory" \
    "$([[ "$(field "$own" exit)" == 0 && "$(field "$own" output)" == *own* ]] && echo 0 || echo 1)"
  ended=$("${cli[@]}" '{"name":"del_channel","args":{"session":"readmode","id":"read-hold"}}' 2>&1)
  say "$ended"
  ok "the held read channel ends on ask" "$(has "$ended" 'ended channel' && echo 0 || echo 1)"
  cli_out=$("${cli[@]}" '{"name":"exec","args":{"session":"readmode","bin":"gongga_cli","id":"read-cli","args":["{\"name\":\"ls_session\",\"args\":{}}"],"wait":12000}}' 2>&1)
  say "$cli_out"
  ok "the gongga_cli route runs as the read account" \
    "$([[ "$(field "$cli_out" exit)" == 0 && "$(field "$cli_out" output)" == *main* ]] && echo 0 || echo 1)"
fi

# 9. The ladder, on the rows: a session tightens its own mode, may not widen it,
#    and may not create a child in a looser one; the operator may do both.
guard_set=$("${cli[@]}" '{"name":"set_session","args":{"id":"guard","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}},"mode":"read"}}' 2>&1)
ok "the operator creates a session in read" "$(has "$guard_set" '"ok":true' && echo 0 || echo 1)"
tighten=$(GONGGA_SESSION=guard "${cli[@]}" '{"name":"set_session","args":{"id":"guard","mode":"read"}}' 2>&1)
ok "a session may tighten its own mode" "$(has "$tighten" '"ok":true' && echo 0 || echo 1)"
widen=$(GONGGA_SESSION=guard "${cli[@]}" '{"name":"set_session","args":{"id":"guard","mode":"all"}}' 2>&1)
say "$widen"
ok "a session may not widen its own mode" \
  "$(has "$widen" '"ok":false' && has "$widen" 'may not widen' && echo 0 || echo 1)"
child=$(GONGGA_SESSION=guard "${cli[@]}" '{"name":"set_session","args":{"id":"guardchild","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}},"mode":"no-del-home"}}' 2>&1)
say "$child"
ok "a session may not create a looser child" \
  "$(has "$child" '"ok":false' && has "$child" 'not a widening' && echo 0 || echo 1)"
wider=$("${cli[@]}" '{"name":"set_session","args":{"id":"guard","mode":"no-del-home"}}' 2>&1)
say "$wider"
ok "the operator may widen it" "$(has "$wider" '"ok":true' && echo 0 || echo 1)"

build=${GONGGA_BUILD:-$(git -C "$root" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}
verdict=$([[ "$fails" == 0 ]] && echo PASS || echo FAIL)
printf '%s · %ss · %s failures · %s skips · %s\n' "$verdict" "$(( $(date +%s) - began ))" "$fails" "$skips" "$build"
exit $([[ "$fails" == 0 ]] && echo 0 || echo 1)
