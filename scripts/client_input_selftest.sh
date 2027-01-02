#!/usr/bin/env bash
# A command is one name and one JSON object; a line is only a spelling of it. What
# the object leaves open is filled from the sticky entries where the command runs,
# so both spellings answer alike. One client is handed the lines in order and every
# claim is read off the frames it wrote.
#
# No server: a client command never reaches one, and an offline client still reads
# and writes its own home. One line of verdict at the end; `-v` prints the frames.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
chome="$work/input-client"
home="$work/input-home"
out="$work/input-frames.log"
hpid="$work/input-holder.pid"
spool="$work/input-intents.json"
verbose=${1:-}
started=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
# The client's words, with the line breaks JSON adds kept out of the way.
seen() { grep -qF -- "$1" "$out"; }

client_bin="$bin/gongga-client.exe"
[[ -x "$client_bin" ]] || client_bin="$bin/gongga-client"
[[ -x "$client_bin" ]] || { echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
client_pid() { [[ -s "$chome/client.lock" ]] && tr -d '\r\n' < "$chome/client.lock"; }

stop_client() {
  local pid
  [[ -s "$hpid" ]] && pid=$(tr -d '\r\n' < "$hpid") && alive "$pid" \
    && taskkill //PID "$pid" //F >/dev/null 2>&1
  rm -f "$hpid"
  # EOF ends it: the client closes its own lock on the way out.
  for _ in $(seq 1 200); do [[ ! -s "$chome/client.lock" ]] && return 0; sleep 0.1; done
  pid=$(client_pid)
  [[ -n "${pid:-}" ]] && alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
}

cleanup() {
  [[ -d "$chome" ]] && stop_client
  rm -rf "$chome" "$home" "$out" "$spool"
}
trap cleanup EXIT

mkdir -p "$work" "$home"
rm -rf "$chome" "$out"; mkdir -p "$chome"

# The one client, handed five lines in order: what a caller with only JSON sends.
"$root/scripts/uv-python.sh" - "$spool" <<'PY'
import json, sys
lines = [
    # Nothing is sticky yet: the same command with no arguments is refused.
    "/set_client_session{}",
    "/set_sticky{\"type\":\"session\",\"value\":\"s1\"}",
    # Now the sticky session is the one a bare object acts on.
    "/set_client_session{}",
    # The other spelling of the same command is filled the same way.
    "/set_client_session --config {\"show\": true}",
    # A stated session wins over the sticky one.
    "/set_client_session{\"session\":\"s2\"}",
]
open(sys.argv[1], "w").write(json.dumps([{"intent": "submit", "line": l} for l in lines]))
PY

: > "$out"
"$root/scripts/uv-python.sh" -c 'import json,os,sys,time
open(sys.argv[2],"w").write(str(os.getpid()))
for item in json.load(open(sys.argv[1])):
    sys.stdout.write(json.dumps(item) + "\n"); sys.stdout.flush()
    time.sleep(1)
time.sleep(60)' "$spool" "$hpid" \
  | "$client_bin" --home "$home" --server 127.0.0.1:1 --key sk-fake \
      --client-home "$chome" --client_only >"$out" 2>&1 &

# Readiness is the last answer, never a sleep.
for _ in $(seq 1 600); do
  seen 'client s2 = false' && break
  sleep 0.1
done
stop_client
say "$(grep -vE 'nothing is listening|offline — reconnecting' "$out")"

seen 'name a session, or set a sticky session first'
ok "with nothing sticky a bare command is refused" $?
seen 'sticky session = s1'
ok "set_sticky writes the entry the window keeps" $?
seen 'client s1 = false; render s1 = false'
ok "a command with no fields takes the sticky session" $?
seen 'client s1 = false; render s1 = true'
ok "the flag spelling is filled the same way" $?
seen 'client s2 = false; render s2 = false'
ok "a stated session wins over the sticky one" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(($(date +%s) - started))
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · client-input-json · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · %ss · client-input-json · %d check(s) · %s\n' "$elapsed" "$fails" "$sha"
  grep -vE 'nothing is listening|offline — reconnecting' "$out" | tail -20 >&2
  exit 1
fi