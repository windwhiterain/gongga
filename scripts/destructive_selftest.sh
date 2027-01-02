#!/usr/bin/env bash
# A command that deletes the home or image-kills a gongga process is refused before it runs.
#
# `crates/server/src/tools/destructive.rs` matches the words a call gives a
# program: a recursive delete of the profile or of the home this server serves,
# or of a directory above either, and a `taskkill /IM` on a harness image are refused
# at the doors a program is told what to do (`exec` starting it, and a line written
# into it). A file is still a file, and a pid kill is still a pid kill -- the match
# refuses those shapes, not deleting or killing.
#
# One server in a temporary home, with a model that answers because the session
# needs one. The profile is a scratch directory of its own, handed to the server
# as `USERPROFILE` and `HOME`: `~` must expand to something whose deletion costs
# nothing, so no scene here can reach the real one.
#
# The client is `ship/skills/gongga/gongga_cli.py`, run by this machine's Python rather
# than through `bin/gongga-cli`: that shim is `uv run`, and a session whose account
# cannot commit uv's cache cannot start it. The file is the same client.
#
# One line of verdict at the end; `-v` keeps the scratch and prints every answer.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }
natives() { cygpath -w "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${GONGGA_BIN:-$root/target/debug}"
tag="destructive-$$"
work="$root/.dev/selftest/$tag"
home="$work/home"
profile="$work/profile"
log="$work/server.log"
verbose=${1:-}
began=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

server_bin="$bin/gongga-server"
[[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
[[ -x "$server_bin" ]] || { echo "build first: cargo build -p gongga-server" >&2; exit 1; }

free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()'
}
# The server speaks UDP: a TCP dial never answers, so readiness is the line it logs.
wait_listening() {
  for _ in $(seq 1 300); do
    grep -q "listening (UDP) local=127.0.0.1:$1" "$log" && return 0
    sleep 0.2
  done
  return 1
}
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
channel_pids() {
  for status in "$home"/channels/*/status; do
    [[ -f "$status" ]] || continue
    "$root/scripts/uv-python.sh" -c 'import json,sys
try: print(json.load(open(sys.argv[1]))["pid"])
except Exception: pass' "$status"
  done
}
# Anything holding this run's home or its profile, found by the path it was given.
holding() {
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process | Where-Object { \$_.CommandLine -like '*$tag*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
cleanup() {
  for pid in $(channel_pids) $(holding); do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  sleep 1
  [[ "$verbose" == "-v" ]] && return 0
  rm -rf "$work" 2>/dev/null || echo "note: $work is still held by a process" >&2
}
trap cleanup EXIT

server_pid=""
fake_pid=""
rm -rf "$work"; mkdir -p "$work" "$home" "$profile/.ssh"
printf 'marker\n' > "$profile/marker"
printf 'marker\n' > "$home/marker"
: > "$log"
port=$(free_port)
fake_port=$(free_port)
"$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/fake.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/fake.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/fake.pid" 2>/dev/null)
for _ in $(seq 1 100); do
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket();s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$fake_port" && break
  sleep 0.2
done

cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "DESTRUCTIVE_SELFTEST_KEY"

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

GONGGA_SHIP_URL="${GONGGA_SHIP_URL:-$(native "$root/ship")}" \
GONGGA_PROVIDERS_CATALOG="$work/roster.toml" \
DESTRUCTIVE_SELFTEST_KEY=sk-fake \
USERPROFILE="$(natives "$profile")" HOME="$(native "$profile")" \
  "$server_bin" --home "$(native "$home")" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &

for _ in $(seq 1 400); do [[ -s "$home/server.lock" ]] && break; sleep 0.2; done
server_pid=$(tr -d '\r\n' < "$home/server.lock" 2>/dev/null)
wait_listening "$port" || { echo "the server never listened on 127.0.0.1:$port; its log is in $log" >&2; exit 1; }
for _ in $(seq 1 600); do [[ -f "$home/ship/skills/gongga/gongga_cli.py" ]] && break; sleep 0.2; done
client="$home/ship/skills/gongga/gongga_cli.py"
[[ -f "$client" ]] || { echo "the home has no client at $client; its log is in $log" >&2; exit 1; }
for _ in $(seq 1 300); do [[ -s "$home/server.http" ]] && break; sleep 0.1; done
http=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null)
[[ -n "$http" ]] || { echo "the server wrote no HTTP endpoint in $home/server.http" >&2; exit 1; }
key=$(tr -d '\r\n' < "$home/server.key")
cli() { "$root/scripts/uv-python.sh" "$client" --home "$(native "$home")" --server "$http" --key "$key" "$1" 2>&1; }

setup=$(cli '{"name":"set_session","args":{"id":"main","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$root")"'"}}}}')
say "$setup"
ok "set_session speaks the config shape" "$([[ "$setup" == *'"ok":true'* ]] && echo 0 || echo 1)"
ok "and the session is born in mode all" "$([[ "$setup" == *'"mode":"all"'* ]] && echo 0 || echo 1)"

# What each scene sends is a shell line, returned with the answer it brought.
scene() { # $1 = channel id, $2 = the line; sets `answer`
  answer=$(cli '{"name":"exec","args":{"session":"main","bin":"bash","id":"'"$1"'","args":["-c","'"$2"'"],"wait":6000}}')
  say "$answer"
}

# The same, with a directory this channel stands in: `rm -rf *` is a different command
# in `<home>` than in a workspace.
scene_at() { # $1 = channel id, $2 = the line, $3 = the cwd
  answer=$(cli '{"name":"exec","args":{"session":"main","bin":"bash","id":"'"$1"'","cwd":"'"$(native "$3")"'","args":["-c","'"$2"'"],"wait":6000}}')
  say "$answer"
}
refused() { # $1 = label
  if [[ "$answer" == *'recursive delete of the home'* ]]; then
    printf '  ok   %s\n' "$1"
  else
    printf '  FAIL %s (not refused)\n' "$1"
    fails=$((fails + 1))
  fi
}
refused_kill() { # $1 = label
  if [[ "$answer" == *'kills processes by image name'* ]]; then
    printf '  ok   %s\n' "$1"
  else
    printf '  FAIL %s (not refused)\n' "$1"
    fails=$((fails + 1))
  fi
}

guarded=$(native "$home")
scene start "rm -rf $guarded"
refused "rm -rf <home> is refused"
ok "and the home is still there" "$([[ -f "$home/gongga.db" ]] && echo 0 || echo 1)"
ok "and no channel was left behind" \
  "$(cli '{"name":"ls_channel","args":{"session":"main","path":""}}' | grep -q 'start' && echo 1 || echo 0)"

scene ancestor "rm -rf $(native "$work")"
refused "rm -rf a directory above it is refused"
scene above-root "rm -rf /"
refused "rm -rf / is refused"

scene tilde 'rm -rf ~'
refused "rm -rf ~ is refused"
scene dollar 'rm -rf $HOME'
refused "rm -rf \$HOME is refused"
scene percent 'rd /s /q %USERPROFILE%'
refused "rd /s /q %USERPROFILE% is refused"
scene wrapped "bash -lc 'rm -rf $guarded/..'"
refused "the same words inside a wrapped shell are refused"
ok "and the scratch profile survived every one of them" \
  "$([[ -f "$profile/marker" ]] && echo 0 || echo 1)"

# Names that empty the directory instead of deleting it: `rm -rf <home>/*`, the dot
# entries, `rm -rf *` standing in the home, and a glob where a parent's name stands --
# which is what `rm -rf $var/*` becomes when `$var` was empty. That last one is asked
# one level down, over this run's own scratch, so a miss costs the scratch.
scene star "rm -rf $guarded/*"
refused "rm -rf <home>/* (everything inside) is refused"
scene dots "rm -rf $guarded/.*"
refused "rm -rf <home>/.* (the dot entries) is refused"
scene above-star "rm -rf $(native "$work")/*"
refused "a glob where a parent's name stands (an empty variable) is refused"
scene_at standing 'rm -rf *' "$home"
refused "rm -rf * standing in the home is refused"

# PowerShell spells the profile differently, and `find` deletes with a switch.
scene ps-env 'Remove-Item -Recurse -Force $env:USERPROFILE'
refused 'Remove-Item -Recurse $env:USERPROFILE is refused'
scene found "find $guarded -maxdepth 1 -delete"
refused 'find <home> -delete is refused'
ok "and none of those reached the home" "$([[ -f "$home/marker" ]] && echo 0 || echo 1)"

# The glob rule refuses the home itself, not a directory under it: cleaning a subdirectory
# is what a session does all day.
mkdir -p "$home/sub"; printf 'junk\n' > "$home/sub/junk"
scene sub-star "rm -rf $guarded/sub/*"
ok "a subdirectory's contents still go" \
  "$([[ -d "$home/sub" && ! -e "$home/sub/junk" ]] && echo 0 || echo 1)"

# What the match does not carry is not a wall: a file is a file, and a directory
# that is nobody's home is a directory.
mkdir -p "$work/scratch/deep"; printf 'x\n' > "$work/scratch/deep/file"
scene scratch "rm -rf $(native "$work/scratch")"
ok "a scratch tree is not the home, and deleting it is not refused" \
  "$([[ ! -e "$work/scratch" ]] && echo 0 || echo 1)"
printf 'probe\n' > "$work/probe"
scene file "rm -f $(native "$work/probe")"
ok "a file is still a file" "$([[ ! -e "$work/probe" ]] && echo 0 || echo 1)"

# `taskkill /IM` on a harness image is refused with or without `/F`; the server
# judging these calls is itself one of the guarded images, so it must survive.
scene kill-tui 'taskkill //IM gongga-tui.exe //F'
refused_kill "taskkill //IM gongga-tui.exe //F (the incident shape) is refused"
scene kill-server 'taskkill /IM gongga-server.exe /F'
refused_kill "taskkill /IM gongga-server.exe /F is refused"
scene kill-client 'taskkill /im GONGGA-CLIENT'
refused_kill "a lowercase /im without .exe or /F is refused"
scene kill-glob 'taskkill /IM gongga-relay* /F'
refused_kill "a wildcard covering a guarded image is refused"
scene kill-wrapped "bash -lc 'taskkill /IM gongga-tui.exe /F'"
refused_kill "the same kill inside a wrapped shell is refused"
ok "and the judging server survived every refused kill" "$(alive "$server_pid" && echo 0 || echo 1)"

scene kill-pid 'taskkill //PID 4294967 //F; echo pid-door-reached'
ok "a kill by pid is not refused" \
  "$([[ "$answer" == *'pid-door-reached'* && "$answer" != *'kills processes by image name'* ]] && echo 0 || echo 1)"
scene kill-other-image 'taskkill //IM no-such-image-9f31.exe //F; echo other-image-reached'
ok "an image name outside the guard table is not refused" \
  "$([[ "$answer" == *'other-image-reached'* && "$answer" != *'kills processes by image name'* ]] && echo 0 || echo 1)"

# The door a running program is spoken to through: the line is a command too.
opened=$(cli '{"name":"exec","args":{"session":"main","bin":"bash"}}')
held=$("$root/scripts/uv-python.sh" -c 'import json,sys
for line in sys.argv[1].splitlines():
    if "cmd_result" not in line: continue
    answer = json.loads(line)["v"]["event"].get("result")
    print(answer.get("id","") if isinstance(answer, dict) else ""); break' "$opened")
ok "a channel is open to write into" "$([[ -n "$held" ]] && echo 0 || echo 1)"
answer=$(cli '{"name":"input_channel","args":{"session":"main","id":"'"$held"'","input":"rm -rf '"$guarded"'\n","wait":2000}}')
say "$answer"
refused "a line written into it is refused too"
ok "and the home survived that as well" "$([[ -f "$home/gongga.db" ]] && echo 0 || echo 1)"
answer=$(cli '{"name":"input_channel","args":{"session":"main","id":"'"$held"'","input":"taskkill /IM gongga-tui.exe /F\n","wait":2000}}')
say "$answer"
refused_kill "a kill written into a running channel is refused too"
ok "and the server survived that as well" "$(alive "$server_pid" && echo 0 || echo 1)"
cli '{"name":"del_channel","args":{"session":"main","path":"'"$held"'"}}' >/dev/null 2>&1

# A clean stop, so the watchdog does not leave a server behind this run.
cli '{"name":"cancel","args":{}}' >/dev/null 2>&1

took=$(( $(date +%s) - began ))
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · %s\n' "$took" "$sha"
else
  printf 'FAIL · %ss · %s · %s check(s)\n' "$took" "$sha" "$fails"
  exit 1
fi
