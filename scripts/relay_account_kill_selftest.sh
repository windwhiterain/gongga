#!/usr/bin/env bash
# The `kill` a channel's `in` says, on the account a home names for its
# channels. A relay that died on that kill left the channel a zombie: `status`
# never said an exit, `del_channel` waited out its deadline on a program that
# was already gone, and nobody could say what became of it. Three scenes with
# the real relay, no server, the account's own password file only named in
# the environment:
#
#   1. the regression: an account's non-interactive bash, which exits on the
#      stdin a `kill` closes first -- the channel must still end, and the
#      relay must live to write the exit;
#   2. a program that never reads stdin: the kill is a real terminate, and the
#      exit it writes is 1;
#   3. the relay's own death: the account's program dies with it, which is the
#      job the relay arms by the handle the logon handed back, never by a pid
#      it cannot open.
#
# One line of verdict at the end; `-v` keeps the scratch.
set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program --
# the relay is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${GONGGA_BIN:-$root/target/debug}"
relay="$bin/gongga-relay.exe"; [[ -x "$relay" ]] || relay="$bin/gongga-relay"
work="$root/.dev/selftest/relay-account-kill-$$"
verbose=${1:-}
began=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

# The account a home names, and where its password lives. The file is only
# named in an environment variable the relay reads it from -- its bytes never
# travel through this script's output or files. `GONGGA_EXEC_USER=` (empty,
# but set) runs the same scenes with no account: the plain path.
account="${GONGGA_EXEC_USER-gongga-agent}"
who=$([[ -n "$account" ]] && echo "the account's" || echo "the plain")
password_file="${GONGGA_EXEC_PASSWORD_FILE:-$(native "$HOME")/.gongga/exec/password}"

[[ -x "$relay" ]] || { echo "build first: mbx build -p gongga-relay" >&2; exit 1; }
[[ -z "$account" || -r "$password_file" ]] || {
  echo "no readable password file at $password_file; this machine has no account to test" >&2
  exit 1
}

# What a run leaves behind, for the cleanup to end by the ids it was told at
# creation -- never by a name or a sweep.
relays=""
programs=""

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }

cleanup() {
  for pid in $relays; do alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1; done
  sleep 1
  # A relay's death ends what it armed; what survived it is the run's own
  # leftovers, ended by pid and best-effort.
  for pid in $programs; do alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1; done
  [[ "$verbose" == "-v" ]] && return 0
  rm -rf "$work" 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$work"

# One channel directory, its program started under the account the home
# names. The relay's own pid is written by the process table at creation --
# the way the server's launch answers it -- never read out of `$!`.
spawn() { # $1 = tag, $2 = program, $3 = the program's args as json
  local dir="$work/$1"
  rm -rf "$dir"; mkdir -p "$dir"
  printf '{"program":"%s","args":[%s],"cwd":"%s","env":[["GONGGA_SESSION","selftest"]],"split_streams":false,"build":"selftest"}' \
    "$2" "$3" "$(native "$work")" > "$dir/cmd"
  : > "$dir/in"
  local relay_win dir_win
  relay_win=$(native "$relay"); dir_win=$(native "$dir")
  local account_env=()
  [[ -n "$account" ]] && account_env=("GONGGA_EXEC_USER=$account" "GONGGA_EXEC_PASSWORD_FILE=$password_file")
  env "${account_env[@]}" powershell -NoProfile -Command "
    \$p = Start-Process -FilePath '$relay_win' -ArgumentList @('--relay', '$dir_win', '--protocol', '2', '--build', 'selftest') -RedirectStandardOutput '$dir_win/relay.log' -RedirectStandardError '$dir_win/relay.err' -PassThru -WindowStyle Hidden
    Set-Content -Path '$dir_win/relay.pid' -Value \$p.Id" >/dev/null 2>&1
  for _ in $(seq 1 100); do [[ -s "$dir/relay.pid" ]] && break; sleep 0.1; done
  relays="$relays $(cat "$dir/relay.pid" 2>/dev/null)"
}

# What `status` says now: the pid the program runs as, and its exit once ended.
field() { # $1 = dir, $2 = field
  python -c 'import json,sys
try:
    print(json.load(open(sys.argv[1] + "/status"))[sys.argv[2]])
except Exception:
    pass' "$1" "$2"
}

wait_started() { # $1 = dir, until `status` names a pid
  for _ in $(seq 1 200); do
    [[ -n "$(field "$1" pid)" ]] && return 0
    sleep 0.1
  done
  return 1
}

wait_ended() { # $1 = dir, until `status` says an exit
  for _ in $(seq 1 200); do
    [[ -n "$(field "$1" exit)" ]] && return 0
    sleep 0.1
  done
  return 1
}

wait_gone() { # $1 = pid
  for _ in $(seq 1 100); do alive "$1" || return 0; sleep 0.1; done
  return 1
}

# 1. The regression: non-interactive bash ends itself on the stdin a `kill`
#    closes first, so the terminate can land on a process that is already
#    gone. The channel must still end, whatever the race answered.
spawn eof-race bash '"--norc","--noprofile"'
wait_started "$work/eof-race"
ok "$who bash started" $?
program=$(field "$work/eof-race" pid); programs="$programs $program"
alive "$program"
ok "$who program runs" $?
printf 'kill\n' >> "$work/eof-race/in"
wait_ended "$work/eof-race"
ok "a kill on a program that exited on the closed stdin still ends the channel" $?
wait_gone "$(cat "$work/eof-race/relay.pid")"
ok "the relay lives to write the exit and then ends" $?
wait_gone "$program"
ok "the program is gone" $?
say "the eof race left in the log: $(grep -h "could not end" "$work/eof-race/relay.err" 2>/dev/null || echo nothing)"

# 2. A program that never reads stdin: the kill is a real terminate, and the
#    exit it writes is the terminate's own 1.
spawn no-stdin ping '"-n","60","127.0.0.1"'
wait_started "$work/no-stdin"
ok "$who ping started" $?
program=$(field "$work/no-stdin" pid); programs="$programs $program"
printf 'kill\n' >> "$work/no-stdin/in"
wait_ended "$work/no-stdin"
ok "the kill ends a program that ignores its stdin" $?
[[ "$(field "$work/no-stdin" exit)" == 1 ]]
ok "and the exit it writes is the terminate's own 1" $?
wait_gone "$program"
ok "the program is gone" $?
! grep -q "could not end" "$work/no-stdin/relay.log" "$work/no-stdin/relay.err" 2>/dev/null
ok "nothing was refused on the way" $?

# 3. The relay's own death ends what it armed: the account's program dies with
#    the relay, which the arming only reaches by the handle the logon handed
#    back -- a pid is one this user cannot open.
spawn armed bash '"--norc","--noprofile"'
wait_started "$work/armed"
ok "$who bash started again" $?
program=$(field "$work/armed" pid); programs="$programs $program"
alive "$program"
ok "it runs" $?
relay_pid=$(cat "$work/armed/relay.pid")
alive "$relay_pid" && taskkill //PID "$relay_pid" //F >/dev/null 2>&1
wait_gone "$program"
ok "the relay's death ends $who program" $?

build=${GONGGA_BUILD:-$(git -C "$root" rev-parse --short=12 HEAD 2>/dev/null || echo unknown)}
verdict=$([[ "$fails" == 0 ]] && echo PASS || echo FAIL)
printf '%s · %ss · %s failures · %s\n' "$verdict" "$(( $(date +%s) - began ))" "$fails" "$build"
exit $([[ "$fails" == 0 ]] && echo 0 || echo 1)
