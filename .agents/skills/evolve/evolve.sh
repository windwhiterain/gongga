#!/usr/bin/env bash
# Self-evolution: replace the selected server, client, or TUI process.
#
# The pieces already exist, they were just never wired together:
#
#   * `cancel` stops the server but *keeps* the running turn as a pending task
#     (`session.rs::request_stop`), finishing any command already in flight so its
#     output is stored rather than reported as stopped, and the next start replays it;
#   * a detached job outlives the server that started it, which is what lets a
#     successor wait outside the process it is about to replace;
#   * `server.lock` is a pid file, so the home is handed over rather than
#     stolen, and a stale pid is recognised as litter.
#
# What was missing is one command that does the swap in the safe order: stage
# the new binary, start the successor *before* stopping the old server (so a
# bad build costs nothing), and only then cancel.
#
#   $PWD/.agents/skills/evolve/evolve.sh stage --parts server,client,ui
#   $PWD/.agents/skills/evolve/evolve.sh launch <stamp>   # server successor, outside this turn's job
#   $PWD/.agents/skills/evolve/evolve.sh swap <stamp>     # apply only the selected parts
#   $PWD/.agents/skills/evolve/evolve.sh status           # what is staged, who is waiting
#   $PWD/.agents/skills/evolve/evolve.sh clean            # kill successors nobody is going to swap
#
# Only the newest stage may take the home. `stage` writes `.dev/evolve-current`,
# a launcher whose stamp is not in there leaves the waiting loop instead of
# racing for the port, and `swap` refuses a stamp that is not current. Without
# that pointer a waiter from an abandoned attempt keeps polling `tasklist` and
# `netstat` five times a second for as long as the old server lives -- forever,
# if nobody was going to swap it -- and when the port finally frees, the *older*
# binary can be the one that wins the race.
#
# Server evolution cancels and preserves the turn; the successor binds the
# port and resumes it. Client-only evolution keeps the window and server. UI
# evolution replaces the window and restarts only the server binary it already
# owned, unless server evolution was also selected.
#
# See DESIGN.md §10 for why the order matters and what is still missing.
set -euo pipefail

# The repo root, found by walking up rather than by counting `../`: this script
# lives inside a skill directory, and a depth written into the code breaks the
# first time it moves.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "$ROOT" != "/" ] && [ ! -f "$ROOT/Cargo.toml" ]; do
  ROOT="$(dirname "$ROOT")"
done
[ -f "$ROOT/Cargo.toml" ] || { echo "evolve: no Cargo.toml above $0" >&2; exit 1; }
# The handover's own scratch: staged binaries, launchers, the pointer at who may take
# the home. `GONGGA_EVOLVE_RUN` exists for the self-test, which has to drive `clean`
# against a directory of its own -- and for two worktrees on one machine, which must
# not share a pointer (`AGENTS.md`: each worktree keeps its own home).
RUN="${GONGGA_EVOLVE_RUN:-$ROOT/.dev}"
# Which stage is allowed to take the home. Written by `stage`, read by every
# launcher and by `swap`.
CURRENT="$RUN/evolve-current"
# Who is evolving at all. `$CURRENT` decides which stage may take the home, but it
# cannot keep two agents apart: it takes whoever writes it last, and the earlier
# launcher then leaves the queue, so one agent's handover is silently replaced by
# another's. AGENTS says agents must not evolve at once -- so the claim lives in a
# directory, made by an atomic `mkdir`, and it lasts as long as the handover does:
# stage, launch, and the successor that binds.
LEASE="$RUN/evolve-lease"
HOME_DIR="${GONGGA_HOME:-$HOME/.gongga}"
BIND="${GONGGA_SERVER:-127.0.0.1:9700}"
PORT="${BIND##*:}"
mkdir -p "$RUN"

# The CLI has to be reachable from a plain bash call, exactly as the model
# would call it: the name on PATH first, then the build in this repo. Both
# spellings are asked for: `gongga` is what a home installed before the command
# was renamed, and a handover has to work across that rename.
#
# A name that exists is not a command that answers. A home whose `bin/gongga-cli`
# still names a python file this build retired answers every question with a
# traceback and a non-zero exit, and `swap` then printed "cancelling" without
# sending anything: the old server kept the home and the successor kept waiting
# (2026-11-14 21:10). So each candidate is asked something harmless and read-only
# first, and only the one that answered is kept.
cli_answers() { # <program>
  local out
  out="$("$1" '{"name":"ls_session","args":{"path":"/"}}' 2>/dev/null)" || return 1
  [ -n "$out" ]
}

CLI=""
CLI_TRIED=""
# This home's own command first -- it is the one a shell started by this server
# types -- then whatever `PATH` calls the command, then this build's tree. A name
# already tried is not asked twice, and one that did not answer does not stop the
# search: only the first answer ends it.
for candidate in   "$HOME_DIR/bin/gongga-cli"   "$HOME_DIR/bin/gongga-cli.exe"   "$HOME_DIR/bin/gongga"   "$HOME_DIR/bin/gongga.exe"   "$(command -v gongga-cli || true)"   "$(command -v gongga-cli.exe || true)"   "$(command -v gongga || true)"   "$(command -v gongga.exe || true)"   "$ROOT/target/debug/gongga-cli.exe"   "$ROOT/target/debug/gongga.exe"; do
  [ -n "$candidate" ] || continue
  [ -x "$candidate" ] || continue
  case " $CLI_TRIED " in
  *" $candidate "*) continue ;;
  esac
  if cli_answers "$candidate"; then
    CLI="$candidate"
    break
  fi
  CLI_TRIED="$CLI_TRIED $candidate"
  echo "note: $candidate did not answer; trying the next command" >&2
done

die() { echo "evolve: $*" >&2; exit 1; }

# Free space on the volume holding this repo, and how full it is.
#
# Every swap says it: iterating on a Rust tree fills a disk, and the moment to
# know is before the build that needs the room, not after it fails. `df` is in
# Git Bash; a platform without it prints nothing rather than failing a handover.
disk_line() {
  local out
  out="$(df -h "$ROOT" 2>/dev/null | tail -n 1)" || return 0
  [ -n "$out" ] || return 0
  printf '%s  (free %s of %s, %s used)\n' "$1" \
    "$(printf '%s' "$out" | awk '{print $4}')" \
    "$(printf '%s' "$out" | awk '{print $2}')" \
    "$(printf '%s' "$out" | awk '{print $5}')"
}

# Reclaims the build tree. Only safe once the old server is gone: on Windows it
# is `target/debug/gongga-server.exe` that holds the lock, so this runs in the
# launcher, after the wait, not in `stage`.
clean_build_tree() {
  local before after
  before="$(df -h "$ROOT" 2>/dev/null | tail -n 1 | awk '{print $4}')"
  # Unsetting CARGO_TARGET_DIR is the point: set, it sends the build somewhere
  # else, while the tree that grows is the default one at $ROOT/target. An empty
  # assignment no longer does it -- cargo 1.98 reads it as a configured empty
  # path and exits 101 without cleaning anything -- so the variable is removed
  # instead. Under mbx that path is a symlink to a managed target, and the tree
  # is restored from the shared cache rather than recompiled.
  if ! ( cd "$ROOT" && env -u CARGO_TARGET_DIR mbx clean ) >/dev/null 2>&1; then
    echo "evolve: mbx clean failed; keeping the tree and carrying on"
    return 0
  fi
  after="$(df -h "$ROOT" 2>/dev/null | tail -n 1 | awk '{print $4}')"
  echo "evolve: mbx clean done (free ${before:-?} -> ${after:-?})"
}

# The successor must not touch the home while the old server still owns it:
# `InstanceLock` refuses, and the UDP port is still bound. So it waits for both
# to go, then `exec`s.
#
# Measured on Windows: `exec` of a native .exe does NOT keep the pid. The bash
# launcher stays alive as the server's parent and the exe gets a fresh pid, so
# `server.lock` and this launcher's pid file disagree by design. `status` uses
# the parent link to recognise that case, and `adopt()`'s ancestor guard is what
# keeps `del_bash` from killing the server through its own parent.
# The template is filled in afterwards, not expanded while it is written.
#
# This used to be an unquoted heredoc, which meant every backtick, `$(...)` and
# `$var` in it ran *at generation time*: a comment that mentioned `tasklist`
# ran tasklist and pasted the whole process table into the launcher, which then
# died on the first line of it. Quoting the template removes the class, and the
# values are spliced in by `fill`, which escapes everything `sed` and the shell
# would otherwise read as syntax.
fill() {
  local value="$1"
  value="${value//\\/\\\\}"
  value="${value//&/\\&}"
  value="${value//|/\\|}"
  printf '%s' "$value"
}

write_launcher() {
  local stamp="$1" exe="$2" old_pid="$3" clean="${4:-0}"
  local argsfile="${5:-}" old_dir="${6:-}"
  local path="$RUN/evolve-$stamp-launch.sh"
  local pidfile="$RUN/evolve-$stamp-launch.pid"
  local beatfile="$RUN/evolve-$stamp-launch.beat"
  sed \
    -e "s|@@STAMP@@|$(fill "$stamp")|g" \
    -e "s|@@EXE@@|$(fill "$exe")|g" \
    -e "s|@@OLD_PID@@|$(fill "$old_pid")|g" \
    -e "s|@@ARGSFILE@@|$(fill "$argsfile")|g" \
    -e "s|@@OLD_CWD@@|$(fill "$old_dir")|g" \
    -e "s|@@HOME_DIR@@|$(fill "$HOME_DIR")|g" \
    -e "s|@@PIDFILE@@|$(fill "$pidfile")|g" \
    -e "s|@@BEATFILE@@|$(fill "$beatfile")|g" \
    -e "s|@@ROOT@@|$(fill "$ROOT")|g" \
    -e "s|@@BIND@@|$(fill "$BIND")|g" \
    -e "s|@@CURRENT@@|$(fill "$CURRENT")|g" \
    -e "s|@@CLEAN@@|$(fill "$clean")|g" \
    -e "s|@@LEASE@@|$(fill "$LEASE")|g" \
    -e "s|@@SERVEDFILE@@|$(fill "$RUN/evolve-$stamp-launch.served")|g" \
    > "$path" <<'LAUNCH'
#!/usr/bin/env bash
# Successor for @@STAMP@@: waits outside the old server, then takes the home.
set -u
# The pid alone is not proof of life: a stale pid file plus a recycled pid
# would look exactly like a waiting successor. The heartbeat is written by the
# loop below, so only a process actually sitting in that loop keeps it fresh.
# The pid file has to hold the *Windows* pid: every check downstream is a
# tasklist query, and under Git Bash $$ is an MSYS pid that tasklist never
# reports -- so a waiting successor would look dead and swap would refuse to
# cancel, which is the whole handover failing. /proc/$$/winpid is the same
# process in the other numbering; $$ is only a fallback for a bash that has no
# /proc (where pids already are what tasklist/ps see).
if [ -r /proc/$$/winpid ]; then
  cat /proc/$$/winpid > '@@PIDFILE@@'
else
  echo $$ > '@@PIDFILE@@'
fi
# The lease names whoever is alive for this handover, and the shell that staged it
# has exited by now: from here on it is this loop.
if [ -d '@@LEASE@@' ]; then
  cat '@@PIDFILE@@' > '@@LEASE@@/pid' 2>/dev/null
fi
CLEAN='@@CLEAN@@'
date +%s > '@@BEATFILE@@'
NEW='@@EXE@@'
OLD_PID='@@OLD_PID@@'
ARGS_FILE='@@ARGSFILE@@'
OLD_DIR='@@OLD_CWD@@'
HOME_DIR='@@HOME_DIR@@'
FALLBACK_BIND='@@BIND@@'

# The old server's own argv, one token per line, read while it is still alive.
# The successor is the same server in a newer binary: same home, same address,
# same owner, same everything a flag said. `exec "$NEW"` with no argv used to
# produce a server nobody owned -- SPEC, Skill: evolve, is that a restart keeps
# the lifetime it had, "e.g. tui spawned server's lifetime bound to tui".
ARGS=()
if [ -s "$ARGS_FILE" ]; then
  while IFS= read -r line; do ARGS+=("$line"); done < "$ARGS_FILE"
fi
flag() { # the value after this flag, empty when it was not named
  local want="$1" i
  for ((i = 0; i < ${#ARGS[@]} - 1; i++)); do
    if [ "${ARGS[i]}" = "$want" ]; then
      printf '%s' "${ARGS[i + 1]}"
      return
    fi
  done
}
NEW_HOME="$(flag --home)"; NEW_HOME="${NEW_HOME:-$HOME_DIR}"
NEW_BIND="$(flag --bind)"; NEW_BIND="${NEW_BIND:-$FALLBACK_BIND}"
NEW_PARENT="$(flag --parent)"
PORT="${NEW_BIND##*:}"

# Nobody owns a home whose window is gone, and a server started with a dead
# --parent stops itself at once -- after resuming the turn it just picked up.
# Taking the home anyway would be a handover into a server that cannot live.
if [ -n "$NEW_PARENT" ] && ! tasklist //FI "PID eq $NEW_PARENT" //NH 2>/dev/null | grep -q "$NEW_PARENT"; then
  echo "evolve: the window that owned the old server (pid $NEW_PARENT) is gone; not taking the home"
  echo "evolve: start a window to get a server again, then stage a handover for it"
  exit 0
fi
# The wait itself has no time cap. A cap on the wait would mean "the handover
# failed because the old server was slow", and AGENTS.md forbids turning a wait
# into a budget: a healthy shutdown may still be draining the cancelled turn,
# and the successor is detached, so waiting costs nobody anything. The loop
# says what it is waiting for, so a stuck handover stays diagnosable.
#
# The one shape that is never healthy is the home's port already released while
# the old pid lingers: the stop path has hung (2026-12-23, a non-reentrant mutex
# re-locked from the same thread froze the runtime drop, and the launcher
# waited forever on a pid whose port was gone). Only that shape, held for a
# grace the port stays free, gets force-ended below. The grace is an env seam
# for the self-test; a real handover leaves it at the default.
HUNG_GRACE="${GONGGA_EVOLVE_HUNG_GRACE:-60}"
port_free_since=0
last_escalation=0

# Image file name of a Windows pid, lower-cased; empty when it is gone or the
# query is blocked. The name is the pid-reuse guard: OLD_PID was read from
# server.lock at stage time, and a recycled pid must not be killed as if it
# were still the server.
image_of() { # pid
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').Name" \
    2>/dev/null | tr -d '\r' | head -n 1 | tr '[:upper:]' '[:lower:]'
}

# Force-end a hung old server in the order its supervised tree needs.
#
# Invariant: never taskkill /T here. /T takes the detached relays that cancel
# with keep_alive left alive and that this handover is about to inherit. The
# supervisor is ended first because it restarts a worker that dies on a signal;
# terminating the supervisor first makes that restart impossible.
force_end_hung_server() { # worker_pid
  local worker="$1" worker_image parent parent_image
  worker_image="$(image_of "$worker")"
  case "$worker_image" in
    gongga-server.exe|gongga-server) ;;
    *)
      echo "evolve: refusing to force-end pid $worker: image '${worker_image:-gone}' is not gongga-server"
      return 1
      ;;
  esac
  parent="$(powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$worker').ParentProcessId" \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' | head -n 1 || true)"
  if [ -n "$parent" ] && [ "$parent" != "$worker" ]; then
    parent_image="$(image_of "$parent")"
    case "$parent_image" in
      gongga-server.exe|gongga-server)
        if taskkill //PID "$parent" //F >/dev/null 2>&1; then
          echo "evolve: force-ended hung supervisor pid $parent (parent of worker $worker)"
        else
          echo "evolve: could not force-end supervisor pid $parent; ending the worker anyway"
        fi
        ;;
      *)
        # An old launcher bash or another parent: it exits on its own once the
        # worker is gone, and it is not this verb's to kill.
        echo "evolve: parent pid $parent is '${parent_image:-gone}', not a gongga-server supervisor; leaving it"
        ;;
    esac
  fi
  if taskkill //PID "$worker" //F >/dev/null 2>&1; then
    echo "evolve: force-ended hung old server pid $worker; the successor takes the home now"
  else
    echo "evolve: could not force-end hung old server pid $worker"
    return 1
  fi
}

tick=0
while :; do
  # Only the newest stage may take the home. A waiter whose attempt was
  # abandoned has to leave: left in the loop it polls tasklist and netstat five
  # times a second for as long as the old server lives, and when the port
  # finally frees it can beat the real successor to it -- with an older binary.
  # No pointer at all (an older stage, a hand-run script) means nothing
  # supersedes this one, so it waits as before.
  superseded=$(cat '@@CURRENT@@' 2>/dev/null || true)
  if [ -n "$superseded" ] && [ "$superseded" != '@@STAMP@@' ]; then
    echo "evolve: stage @@STAMP@@ was superseded by $superseded; leaving the queue"
    exit 0
  fi
  alive=0
  if [ -n "$OLD_PID" ] && tasklist //FI "PID eq $OLD_PID" //NH 2>/dev/null | grep -q "$OLD_PID"; then
    alive=1
  fi
  # Only a *bound* socket is the home still taken. `grep -c ":$PORT"` counted any
  # line mentioning the port, and a window retrying in a loop puts its own
  # `SYN_SENT` row there with this port as the *foreign* address -- so a waiter
  # left behind by a handover that already succeeded would read "still bound"
  # forever and never take the home it was waiting for. The second column is the
  # local address, and a bound socket is the one that ends with the port there.
  listening=$(netstat -ano 2>/dev/null | awk -v port=":$PORT" '$2 ~ (port "$") { n++ } END { print n + 0 }')
  now_secs="$(date +%s)"
  # Escalate only in the exact hung shape: port released but the pid alive.
  # Any other combination resets the grace -- a bound port still has a live
  # socket owner, and a dead pid is the ordinary handover condition below.
  if [ "$alive" = 1 ] && [ "$listening" = 0 ]; then
    if [ "$port_free_since" = 0 ]; then
      port_free_since="$now_secs"
    elif [ $((now_secs - port_free_since)) -ge "$HUNG_GRACE" ] \
      && [ $((now_secs - last_escalation)) -ge "$HUNG_GRACE" ]; then
      echo "evolve: old pid $OLD_PID released port $PORT but stayed alive for ${HUNG_GRACE}s; the stop path is hung; force-ending it"
      force_end_hung_server "$OLD_PID" || true
      # A fresh grace before any retry, so a denied taskkill is not retried every tick.
      last_escalation="$now_secs"
      port_free_since="$now_secs"
    fi
  else
    port_free_since=0
  fi
  if [ "$alive" = 0 ] && [ "$listening" = 0 ]; then
    cd '@@ROOT@@'
    # `--clean` wipes the build tree, and the old server is still holding pieces
    # of it: a copy of its head is what runs, but the tree it was built from is
    # busy until it exits. This is the one moment when it is not.
    if [ "$CLEAN" = 1 ]; then
      echo "evolve: mbx clean before taking the home"
      env -u CARGO_TARGET_DIR mbx clean || echo "evolve: mbx clean failed; carrying on"
    fi
    # The successor runs in the directory the old server ran in, not in the home:
    # that inherited directory is what a new session with no `--cwd` opens in
    # (see cli::server::command), and the old process cannot be asked by now.
    if ! cd "$OLD_DIR"; then
      echo "evolve: the old server's directory $OLD_DIR is gone; taking the home from $NEW_HOME"
      cd "$NEW_HOME" || { echo "evolve: no home at $NEW_HOME; not taking it" >&2; exit 1; }
    fi
    echo "evolve: taking the home as $NEW_HOME on $NEW_BIND${NEW_PARENT:+ for window $NEW_PARENT} (${#ARGS[@]} argument(s) carried over, from $PWD)"
    # The staged file is the server itself. Startup installs its command pair
    # and relay into the home; client and TUI evolution use their own staged
    # binaries in the same directory.
    # The home is this process's now: a claim left behind would block the next
    # handover until somebody noticed it was stale.
    rm -rf '@@LEASE@@'
    # This process is the server from here on. A pid file left behind reads as a
    # successor still waiting, and `clean` kills waiters -- it would follow this
    # pid down the tree and take the server with it. The heartbeat goes too: it
    # is the one thing `swap` reads as "somebody is ready to take the home".
    rm -f '@@PIDFILE@@' '@@BEATFILE@@'
    printf '%s\n' "$now_secs" > '@@SERVEDFILE@@'
    exec "$NEW" "${ARGS[@]}"
  fi
  printf '%s\n' "$now_secs" > '@@BEATFILE@@'
  if [ $((tick % 60)) = 0 ]; then
    echo "evolve: waiting for the home (old pid ${OLD_PID:-none} alive=$alive, port $PORT still bound=$listening)"
  fi
  tick=$((tick + 1))
  # Fast while a handover is expected, slow once it is not. Each tick spawns
  # `tasklist` and `netstat`, and a waiter left behind by an abandoned attempt
  # polls forever: three of those at 5Hz exhausted MSYS's fork on this machine,
  # which then failed inside unrelated shells. Waiting is not urgent enough to
  # cost a process spawn every 200ms for minutes.
  if [ "$tick" -le 25 ]; then sleep 0.2; else sleep 1; fi
done
LAUNCH
  chmod +x "$path"
  # A launcher that does not parse is worse than none: `swap` would cancel the
  # old server for a successor that cannot start.
  bash -n "$path" || die "generated launcher $path does not parse"
  echo "$path"
}

# The parent pid of a live process, or nothing. PowerShell because it is the one
# thing on this platform that answers without extra tooling.
parent_of() {
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ParentProcessId" \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' || true
}

# Whether `candidate` is the server, or the process it hangs from.
#
# # Invariant
#
# A `taskkill /T` aimed at either of these takes the server with it, so no verb here
# may choose one.
#
# Measured on Windows 2026-11-02, and it shrinks what this can honestly be: `exec` of
# a native exe leaves the launcher bash **dead**, and the pids MSYS records as
# `ParentProcessId` are not the Windows pids of the visible bash processes (a
# three-level chain reported ppids belonging to processes already gone). So a walk up
# the tree is not answerable here, and a stale pid could even be reused by something
# unrelated. Two facts are answerable, and they cover the shapes that exist: the
# launcher kept the pid (unix `exec`), or the launcher survived as the server's
# parent. Everything else is a dead pid the loop never reaches.
same_as_server() { # candidate server_pid
  local candidate="$1" server_pid="$2"
  [ -n "$server_pid" ] || return 1
  [ "$candidate" = "$server_pid" ] && return 0
  [ "$(parent_of "$server_pid")" = "$candidate" ]
}

# The directory of a channel that answers, found by asking it.
#
# # Invariant
#
# Its program is the one hand on this machine that is in no job of the server's:
# relays are spawned detached, and `swap` cancels with `keep_alive`, which leaves
# the program running. A successor handed to it therefore outlives the server it
# replaces.
#
# A live pid is not enough to hand a handover to: a relay whose program lost its
# stdin keeps running and reads nothing, and its row looks exactly like a working
# one. So each candidate is asked to write a file, and one that does not answer
# in two seconds is passed over -- the cost of a wrong choice is the home.
live_channel() {
  local dir pid probe i
  for dir in "$HOME_DIR"/channels/*/; do
    [ -f "$dir/status" ] || continue
    grep -q '"exit":null' "$dir/status" 2>/dev/null || continue
    pid="$(sed -n 's/.*"pid":\([0-9]*\).*/\1/p' "$dir/status")"
    alive "$pid" || continue
    # Spelled the way the shell that redirects reads it: `HOME_DIR` can be the
    # Windows form the server exports, and `>` eats a backslash path.
    probe="$(cygpath -u "$HOME_DIR" 2>/dev/null || printf '%s' "$HOME_DIR")/channel-probe-$$-${RANDOM}"
    rm -f "$probe"
    printf 'input %s\n' \
      "$(printf 'echo ok > %s\n' "$probe" | base64 -w0)" >>"$dir/in"
    for i in $(seq 1 20); do
      if [ -f "$probe" ]; then
        rm -f "$probe"
        printf '%s\n' "$dir"
        return 0
      fi
      sleep 0.1
    done
    rm -f "$probe"
    echo "note: ${dir%/} (pid $pid) answers nothing; trying the next channel" >&2
  done
  return 1
}

# The command line of a running process, as one string; failure when it cannot
# be read at all.
server_cmdline() { # pid
  local pid="$1"
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
      # Through PowerShell, not `wmic`: this machine's security policy blacklists
      # wmic.exe, and a blocked program is not a program that can be retried. The
      # query is the same one `parent_of` already makes.
      powershell -NoProfile -Command \
        "(Get-CimInstance Win32_Process -Filter 'ProcessId=$pid').CommandLine" \
        2>/dev/null | tr -d '\r' | sed '/^$/d'
      ;;
    *)
      [ -r "/proc/$pid/cmdline" ] || return 1
      tr '\0' '\n' < "/proc/$pid/cmdline" | sed '/^$/d'
      ;;
  esac
}

# The argv of a running process, one token per line, argv[0] included.
#
# Split the way a command line is split -- honouring the double quotes a value
# with a space arrives in -- so a path stays one token.
server_tokens() { # pid
  server_cmdline "$1" | awk '
    BEGIN { out = ""; inq = 0 }
    {
      s = $0
      for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (c == "\"") { inq = !inq; continue }
        if (c == " " && !inq) { if (out != "") { print out; out = "" } continue }
        out = out c
      }
      if (out != "") { print out; out = "" }
    }'
}

# The flags that decide how a server is reachable and who owns it, read from the
# server that is running now: one "flag<TAB>value" line each.
#
# SPEC, Skill: evolve: "restart server should still keep its lifetime, e.g. tui
# spawned server's lifetime bound to tui". The window that owns the old server is
# named in its `--parent`, so the successor has to name the same window: an
# `exec "$NEW"` with no argv produces a server nobody owns, which is a lifetime
# that silently changed hands to nobody.
running_flags() { # pid
  server_tokens "$1" | awk '
    tok { print flag "\t" $0; tok = 0; next }
    $0 == "--home" || $0 == "--bind" || $0 == "--parent" { flag = $0; tok = 1 }'
}

# One flag of a running server, empty when it was not named.
flag_of() { # pid, flag
  running_flags "$1" | awk -F '\t' -v want="$2" '$1 == want { print $2; exit }'
}

# One field of a stage manifest. Values may contain `=`, so only the first one is
# the separator.
field_of_stamp() { # stamp, field
  awk -v want="$2" 'index($0, want "=") == 1 { sub(/^[^=]*=/, ""); print; exit }' \
    "$RUN/evolve-$1.txt" 2>/dev/null
}

running_pid() {
  local pid
  pid="$(cat "$HOME_DIR/server.lock" 2>/dev/null || true)"
  [ -n "$pid" ] || return 1
  tasklist //FI "PID eq $pid" //NH 2>/dev/null | grep -q "$pid" || return 1
  echo "$pid"
}

# This shell's pid in the numbering every check downstream uses.
win_pid() {
  if [ -r "/proc/$$/winpid" ]; then cat "/proc/$$/winpid"; else echo $$; fi
}

alive() { # windows pid
  [ -n "${1:-}" ] || return 1
  tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"
}

lease_stamp() { cat "$LEASE/stamp" 2>/dev/null || true; }

# Whether a lease is still somebody's: a process alive for it, or -- before a
# successor exists -- a stage that finished and is waiting to be launched. That
# window is the one worth guarding: `stage` writes the claim and exits, and the
# operator launches a moment later. Reading only pids would call it abandoned and
# let the next agent take it, which is exactly the supersede this forbids.
lease_live() {
  local stamp pid launcher
  stamp="$(lease_stamp)"
  pid="$(cat "$LEASE/pid" 2>/dev/null || true)"
  launcher="$(cat "$RUN/evolve-$stamp-launch.pid" 2>/dev/null || true)"
  if alive "$pid" || alive "$launcher"; then
    return 0
  fi
  # The window between `stage` and `launch` is worth guarding, and the *absence* of
  # anything `launch` writes is what makes it that window. Once a launcher's pid,
  # beat or outside claim is on disk, the question is whether the process is alive
  # -- and it is not -- so the handover is abandoned, not waiting.
  #
  # Without those three checks a `stamp.txt` alone held the lease forever: a
  # successor that died with the server it was waiting to replace (2026-11-14
  # 21:19) left `launch.pid` and `launch.beat` behind, `status` still said "is
  # waiting to take the home", and every later `stage` was refused with "another
  # handover is in flight" until somebody noticed the stale directory.
  [ -n "$stamp" ] && [ "$stamp" = "$(cat "$CURRENT" 2>/dev/null || true)" ] \
    && [ -f "$RUN/evolve-$stamp.txt" ] \
    && [ ! -f "$RUN/evolve-$stamp-launch.outside" ] \
    && [ ! -f "$RUN/evolve-$stamp-launch.pid" ] \
    && [ ! -f "$RUN/evolve-$stamp-launch.beat" ]
}

# Takes the lease for `stamp`, or stops and says who holds it.
#
# # Invariant
#
# One handover at a time. A holder is whoever is alive for it -- the staging shell,
# or the successor it left waiting -- and a lease whose holders are all gone is
# taken over with a word rather than blocking a later agent forever.
take_lease() { # stamp
  local stamp="$1"
  if mkdir "$LEASE" 2>/dev/null; then
    printf '%s\n' "$stamp" > "$LEASE/stamp"
    win_pid > "$LEASE/pid"
    LEASE_HELD=1
    return 0
  fi
  local holder pid who
  holder="$(lease_stamp)"
  pid="$(cat "$LEASE/pid" 2>/dev/null || true)"
  who="stage ${holder:-unknown}"
  if lease_live; then
    if alive "$pid"; then who="$who (pid $pid)"; else who="$who (staged, not launched yet)"; fi
    die "another handover is in flight: $who. \
Two agents must not evolve at once -- run '$0 status' to see it, '$0 swap ${holder:-<stamp>}' \
if it is staged and yours, or '$0 clean' if it is abandoned."
  fi
  echo "note: stage ${holder:-unknown} left its lease behind and is gone; taking it over"
  rm -rf "$LEASE"
  mkdir "$LEASE" || die "cannot take $LEASE"
  printf '%s\n' "$stamp" > "$LEASE/stamp"
  win_pid > "$LEASE/pid"
  LEASE_HELD=1
}

# Drops the lease unless the handover has been handed to a successor.
release_lease() {
  [ "${LEASE_HELD:-0}" = 1 ] && rm -rf "$LEASE"
  LEASE_HELD=0
}

cmd_stage() {
  local clean=0 parts=server owner=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --all) parts=server,client,ui ;;
      --clean) clean=1 ;;
      --parts)
        [ "$#" -ge 2 ] || die "--parts needs server,client,ui"
        parts="$2"; shift 1 ;;
      --parts=*) parts="${1#--parts=}" ;;
      --owner)
        [ "$#" -ge 2 ] || die "--owner needs a TUI pid"
        owner="$2"; shift 1 ;;
      --owner=*) owner="${1#--owner=}" ;;
      *) die "unknown stage option $1" ;;
    esac
    shift
  done

  local server=0 client=0 ui=0 part normalized=""
  local -a wanted=()
  IFS=',' read -r -a wanted <<< "$parts"
  for part in "${wanted[@]}"; do
    case "$part" in
      server) server=1 ;;
      client) client=1 ;;
      ui) ui=1; client=1 ;;
      "") ;;
      *) die "unknown evolve part $part; choose server,client,ui" ;;
    esac
  done
  [ "$server" = 1 ] || [ "$client" = 1 ] || die "--parts must select at least one part"
  [ "$server" = 1 ] && normalized=server
  if [ "$client" = 1 ]; then
    [ -n "$normalized" ] && normalized="$normalized,client"
    [ -z "$normalized" ] && normalized=client
  fi
  if [ "$ui" = 1 ]; then
    [ -n "$normalized" ] && normalized="$normalized,ui"
    [ -z "$normalized" ] && normalized=ui
  fi
  parts="$normalized"

  local stamp
  stamp="$(date +%Y%m%d-%H%M%S)"
  take_lease "$stamp"
  trap 'release_lease' EXIT INT TERM

  disk_line "disk:"
  echo "== build =="
  ( cd "$ROOT" && mbx build ) || die "building the harness failed"
  # The dirty tree this build compiled may raise VERSION without a commit hook ever
  # firing. Judge the chain the way the build sees it and refuse while the old server
  # still owns the home: a successor missing a migrator dies in bring_forward before
  # swap cancels anything.
  bash "$ROOT/scripts/migrate_chain_check.sh" --root "$ROOT" \
    || die "the build raises VERSION past a migrator not committed on ship HEAD; publish it first (scripts/ship.sh -m ...)"

  local suffix="" stage program source build sha
  [ -f "$ROOT/target/debug/gongga-server.exe" ] && suffix=".exe"
  stage="$RUN/evolve-$stamp"
  mkdir -p "$stage" || die "cannot create $stage"
  for program in gongga-server gongga-client gongga-tui gongga-relay; do
    source="$ROOT/target/debug/$program$suffix"
    [ -f "$source" ] || die "no built $source"
    cp "$source" "$stage/$program$suffix" || die "copying $program failed"
  done
  if [ -n "${GONGGA_BUILD:-}" ]; then
    build="$GONGGA_BUILD"
  else
    sha="$(git -C "$ROOT" rev-parse --short=12 HEAD 2>/dev/null || true)"
    if [ -z "$sha" ]; then
      build=unknown
    elif [ -n "$(git -C "$ROOT" status --porcelain 2>/dev/null)" ]; then
      build="$sha-dirty"
    else
      build="$sha"
    fi
  fi

  local old_pid old_home="$HOME_DIR" old_bind="$BIND" old_parent="" old_dir=""
  local argsfile="$RUN/evolve-$stamp-args" launcher="" exe="$stage/gongga-server$suffix"
  old_pid="$(running_pid || true)"
  [ -n "$old_pid" ] || echo "note: no live server holds $HOME_DIR/server.lock"
  : > "$argsfile"
  if [ -n "$old_pid" ]; then
    if [ "$server" = 1 ] || [ -z "$owner" ]; then
      [ -n "$(server_cmdline "$old_pid" 2>/dev/null)" ] || die "cannot read pid $old_pid's command line; refusing to guess the successor or owner"
    fi
    if [ -n "$(server_cmdline "$old_pid" 2>/dev/null)" ]; then
      server_tokens "$old_pid" | tail -n +2 > "$argsfile"
      old_home="$(flag_of "$old_pid" --home)"; [ -n "$old_home" ] || old_home="$HOME_DIR"
      old_bind="$(flag_of "$old_pid" --bind)"; [ -n "$old_bind" ] || old_bind="$BIND"
      old_parent="$(flag_of "$old_pid" --parent)"
      echo "old server: home $old_home, bind $old_bind, owner ${old_parent:-none}"
    fi
  fi
  [ -n "$owner" ] || owner="$old_parent"
  if [ "$client" = 1 ]; then
    [ -n "$owner" ] || die "client/UI evolution needs --owner <tui-pid>; this server names no --parent"
    alive "$owner" || die "TUI owner pid $owner is not alive"
    local owner_name
    owner_name="$(powershell -NoProfile -Command "(Get-CimInstance Win32_Process -Filter 'ProcessId=$owner').Name" 2>/dev/null | tr -d '\r' | head -n 1)"
    case "$(printf '%s' "$owner_name" | tr '[:upper:]' '[:lower:]')" in
      gongga-tui|gongga-tui.exe) ;;
      *) die "owner pid $owner is ${owner_name:-unknown}, not gongga-tui" ;;
    esac
    if [ -n "$old_parent" ] && [ "$old_parent" != "$owner" ]; then
      die "server belongs to window $old_parent, not requested window $owner"
    fi
  fi
  if [ "$server" = 1 ]; then
    [ -n "$old_pid" ] || die "server evolution needs a live server on $HOME_DIR"
    old_dir="$(head -n 1 "$HOME_DIR/server.cwd" 2>/dev/null | tr -d '\r' || true)"
    if [ -z "$old_dir" ]; then
      old_dir="$ROOT"
      echo "note: no $HOME_DIR/server.cwd; the successor runs in $old_dir"
    else
      echo "old_dir=$old_dir"
    fi
    launcher="$(write_launcher "$stamp" "$exe" "$old_pid" "$clean" "$argsfile" "$old_dir")"
  fi

  echo "$stamp" > "$CURRENT"
  {
    echo "stamp=$stamp"
    echo "stage=$stage"
    echo "parts=$parts"
    echo "build=$build"
    echo "owner=${owner:-none}"
    echo "server=$stage/gongga-server$suffix"
    echo "client=$stage/gongga-client$suffix"
    echo "tui=$stage/gongga-tui$suffix"
    echo "relay=$stage/gongga-relay$suffix"
    echo "old_pid=${old_pid:-none}"
    echo "old_home=$old_home"
    echo "old_bind=$old_bind"
    echo "old_owner=${old_parent:-none}"
    echo "old_dir=$old_dir"
    echo "old_args=$argsfile"
    echo "launcher=$launcher"
  } > "$RUN/evolve-$stamp.txt"
  cat "$RUN/evolve-$stamp.txt"
  echo
  if [ "$server" = 1 ]; then
    echo "next: launch the server successor outside this job, then swap"
    echo "  $0 launch $stamp"
  fi
  echo "  $0 swap $stamp"
  echo
  if [ "$clean" = 1 ] && [ "$server" = 1 ]; then
    echo "armed: the successor runs 'mbx clean' after the old server is gone, before it binds"
  fi
  LEASE_HELD=0
  echo "an earlier attempt still waiting will leave on its own; 'clean' says who is left"
}

# Starts a stage's launcher where the cancel cannot reach it.
#
# # Invariant
#
# The successor has to outlive the server it replaces, so it may not be a child
# of anything that server's job holds -- and a shell of the turn being cancelled
# is exactly that. A channel's program is not: relays are detached, and `swap`
# cancels with `keep_alive`, which leaves the program running. So the launcher is
# handed to a live channel instead of being started from this shell.
cmd_launch() {
  local stamp="${1:?usage: evolve.sh launch <stamp>}"
  case ",$(field_of_stamp "$stamp" parts)," in
    *,server,*) ;;
    *) die "stage $stamp does not select server; run swap $stamp" ;;
  esac
  local launcher="$RUN/evolve-$stamp-launch.sh"
  [ -f "$launcher" ] || die "no launcher for $stamp; run stage first"
  local ch
  ch="$(live_channel || true)"
  [ -n "$ch" ] || die "no live channel to start the successor from; \
open a window (its shell keeps one) and retry"

  local log="$RUN/evolve-$stamp-launch.log" cmd pid i
  # A pid or a beat left by an earlier attempt would be read as this one waiting.
  rm -f "$RUN/evolve-$stamp-launch.pid" "$RUN/evolve-$stamp-launch.beat"
  cmd="bash $(printf '%q' "$launcher") </dev/null >>$(printf '%q' "$log") 2>&1 &"
  printf 'input %s\n' "$(printf '%s\n' "$cmd" | base64 -w0)" >>"$ch/in"
  echo "successor handed to ${ch%/} (that program is in no job of this server)"

  for i in $(seq 1 100); do
    pid="$(cat "$RUN/evolve-$stamp-launch.pid" 2>/dev/null || true)"
    [ -n "$pid" ] && break
    sleep 0.1
  done
  [ -n "$pid" ] || die "the channel did not start it; see $log"
  for i in $(seq 1 100); do
    [ -s "$RUN/evolve-$stamp-launch.beat" ] && break
    sleep 0.1
  done
  [ -s "$RUN/evolve-$stamp-launch.beat" ] || die "pid $pid never beat; see $log"
  # The claim `swap` reads: this successor came from a program a cancel cannot
  # end. Its pid and heartbeat look the same either way -- only the one that
  # started it knows which process tree it is in, so it says so here.
  printf '%s\n' "${ch%/}" >"$RUN/evolve-$stamp-launch.outside"
  echo "successor pid $pid is waiting; swap $stamp hands the home to it"
}

cmd_swap() {
  local stamp="${1:?usage: evolve.sh swap <stamp>}"
  local stage parts build owner exe client tui
  stage="$(field_of_stamp "$stamp" stage)"
  [ -n "$stage" ] || die "stage $stamp predates independent binary staging; run stage again"
  parts="$(field_of_stamp "$stamp" parts)"
  build="$(field_of_stamp "$stamp" build)"
  owner="$(field_of_stamp "$stamp" owner)"
  exe="$(field_of_stamp "$stamp" server)"
  client="$(field_of_stamp "$stamp" client)"
  tui="$(field_of_stamp "$stamp" tui)"
  [ -f "$exe" ] || die "no staged server for $stamp"
  [ -f "$client" ] || die "no staged client for $stamp"
  [ -f "$tui" ] || die "no staged TUI for $stamp"

  local current
  current="$(cat "$CURRENT" 2>/dev/null || true)"
  if [ -z "$current" ]; then
    echo "note: no $CURRENT; not checking whether $stamp is the newest stage"
  elif [ "$stamp" != "$current" ]; then
    die "stage $stamp is not the current evolution target (current: $current); run stage again if you meant the newest build"
  fi
  local holder
  holder="$(lease_stamp)"
  if [ -n "$holder" ] && [ "$holder" != "$stamp" ]; then
    die "stage $holder holds the evolution lease, not $stamp; run '$0 status'"
  fi
  if [ -z "$CLI" ] || [ ! -x "$CLI" ]; then
    die "no gongga CLI answered${CLI_TRIED:+ (tried:$CLI_TRIED)}; nothing was changed"
  fi

  # Invariant: a successor is proved on a disposable copy before any request can
  # cancel the old server. The copy uses SQLite backup, so a live WAL is a
  # consistent snapshot rather than a racing file copy.
  case ",$parts," in
    *,server,*)
      local copy_home check_home check_log
      copy_home="$RUN/evolve-$stamp-check-home"
      check_home="$(cygpath -w "$copy_home" 2>/dev/null || printf '%s' "$copy_home")"
      check_log="$RUN/evolve-$stamp-dry-run.log"
      rm -rf "$copy_home"
      if ! uv run --no-project python "$ROOT/.agents/skills/evolve/copy_home.py" \
        "$(cygpath -w "$HOME_DIR" 2>/dev/null || printf '%s' "$HOME_DIR")" "$check_home" \
        >"$check_log" 2>&1; then
        cat "$check_log" >&2
        rm -rf "$copy_home"
        die "could not copy $HOME_DIR for the successor dry run; nothing was changed"
      fi
      if GONGGA_HOME="$check_home" "$exe" --home "$check_home" --dry-run >>"$check_log" 2>&1; then
        grep -m1 '^dry run ok' "$check_log" || true
      else
        code=$?
        cat "$check_log" >&2
        rm -rf "$copy_home"
        die "the successor dry run failed on the copied home (exit $code, above); not cancelling -- the old server keeps the home and this turn keeps running"
      fi
      rm -rf "$copy_home"
      ;;
  esac

  # Client/UI requests go first. A UI handoff of an owned server cancels that
  # server itself; an unowned server stays up until the explicit server branch
  # below, when server was selected.
  case ",$parts," in
    *,client,*|*,ui,*)
      case "$owner" in
        ''|none) die "stage $stamp has no TUI owner" ;;
        *[!0-9]*) die "stage $stamp has invalid owner $owner" ;;
      esac
      alive "$owner" || die "TUI owner pid $owner is gone; nothing was requested"
      local request
      request="$(uv run --no-project python - "$owner" "$parts" "$build" "$client" "$tui" <<'PY'
import json
import sys
print(json.dumps({
    "name": "request_evolve",
    "args": {
        "owner": str(int(sys.argv[1])),
        "parts": sys.argv[2],
        "build": sys.argv[3],
        "client": sys.argv[4],
        "tui": sys.argv[5],
    },
}))
PY
)"
      "$CLI" "$request" || die "the client/UI evolution request was refused; no server cancel was sent"
      ;;
  esac

  case ",$parts," in
    *,server,*) ;;
    *) release_lease; return 0 ;;
  esac

  local launch_pid
  launch_pid="$(cat "$RUN/evolve-$stamp-launch.pid" 2>/dev/null || true)"
  [ -n "$launch_pid" ] || die "successor was never launched; not cancelling"
  tasklist //FI "PID eq $launch_pid" //NH 2>/dev/null | grep -q "$launch_pid" \
    || die "successor pid $launch_pid is gone; not cancelling"
  local beat now
  beat="$(cat "$RUN/evolve-$stamp-launch.beat" 2>/dev/null || echo 0)"
  now="$(date +%s)"
  [ $((now - beat)) -le 10 ] || die "successor pid $launch_pid has no fresh heartbeat; not cancelling"
  [ -f "$RUN/evolve-$stamp-launch.outside" ] || die "successor pid $launch_pid was not started by '$0 launch'; run '$0 launch $stamp' and swap again"

  local pid
  pid="$(running_pid || true)"
  [ -n "$pid" ] || die "no live server on $HOME_DIR; refusing to cancel"
  disk_line "disk before:"
  echo "old server pid $pid; successor $exe (pid $launch_pid) is waiting"
  echo "cancelling: this turn is cancelled and preserved, the successor resumes it"
  local out
  if ! out="$("$CLI" '{"name":"cancel","args":{"keep_alive":true}}' 2>&1)"; then
    case "$out" in
    *"keep_alive"*)
      echo "note: this server predates keep_alive; cancelling plainly" >&2
      "$CLI" '{"name":"cancel","args":{}}'
      ;;
    *) echo "$out" >&2 ;;
    esac
  fi
}

cmd_status() {
  disk_line "disk:"
  local current_stamp
  current_stamp="$(cat "$CURRENT" 2>/dev/null || echo none)"
  echo "current: $current_stamp"
  if [ -f "$RUN/evolve-$current_stamp.txt" ]; then
    echo "parts: $(field_of_stamp "$current_stamp" parts)"
    echo "build: $(field_of_stamp "$current_stamp" build)"
    echo "owner: $(field_of_stamp "$current_stamp" owner)"
    echo "stage: $(field_of_stamp "$current_stamp" stage)"
  fi
  local armed_launcher
  armed_launcher="$RUN/evolve-$(cat "$CURRENT" 2>/dev/null)-launch.sh"
  if grep -q "^CLEAN='1'$" "$armed_launcher" 2>/dev/null; then
    echo "armed: the current successor runs 'mbx clean' before it binds"
  fi
  local holder holder_pid holder_launcher
  holder="$(lease_stamp)"
  if [ -d "$LEASE" ]; then
    holder_pid="$(cat "$LEASE/pid" 2>/dev/null || true)"
    if ! lease_live; then
      echo "lease: stage ${holder:-unknown} (holder gone; the next stage takes it over)"
    elif [ -f "$RUN/evolve-$holder-launch.pid" ]; then
      echo "lease: stage ${holder:-unknown} (pid ${holder_pid:-?}) is waiting to take the home"
    elif case ",$(field_of_stamp "$holder" parts)," in *,server,*) true ;; *) false ;; esac; then
      echo "lease: stage ${holder:-unknown} is staged; launch its server successor, then swap"
    else
      echo "lease: stage ${holder:-unknown} is staged; swap applies its client/UI request"
    fi
  fi
  local server_pid bound
  server_pid="$(cat "$HOME_DIR/server.lock" 2>/dev/null || echo none)"
  echo "server.lock: $server_pid"
  # The same rule the successor waits on: a socket bound here, not a client
  # reaching for this port from somewhere else.
  bound="$(netstat -ano 2>/dev/null | awk -v port=":$PORT" '$2 ~ (port "$")')"
  if [ -n "$bound" ]; then printf '%s\n' "$bound"; else echo "port $PORT: not bound"; fi
  echo "staged:"
  ls -t "$RUN"/evolve-*.txt 2>/dev/null | head -n 3
  echo "successors:"
  local current f p stamp mark
  current="$(cat "$CURRENT" 2>/dev/null || true)"
  for f in "$RUN"/evolve-*-launch.pid; do
    [ -e "$f" ] || continue
    p="$(cat "$f")"
    stamp="$(basename "$f")"
    stamp="${stamp#evolve-}"
    stamp="${stamp%-launch.pid}"
    tasklist //FI "PID eq $p" //NH 2>/dev/null | grep -q "$p" || continue
    # One rule for both verbs: neither the server nor the process it hangs from is a
    # waiter -- `taskkill /T` on either takes the server down.
    if same_as_server "$p" "$server_pid"; then
      echo "  $stamp: pid $p is the server or the process it hangs from"
      continue
    fi
    mark=""
    if [ "$stamp" = "$current" ]; then
      mark=" (current)"
    else
      mark=" (superseded; 'clean' ends it)"
    fi
    echo "  $stamp: pid $p waiting$mark"
  done
}

# Ends successors nobody is going to swap, and optionally the files they left.
#
# The reason this exists rather than being automatic on every `stage`: a waiter
# that predates the supersede check in the launcher loop has no way out, and a
# machine that has been evolving for a while has a pile of them. Each one is
# five `tasklist`/`netstat` rounds a second, forever, and every later server
# adopts it, so it also shows up in `list_bash` as a job that cannot be used.
cmd_clean() {
  local artifacts=0
  [ "${1:-}" = "--artifacts" ] && artifacts=1
  local current f p stamp server_pid live_stamp removed
  local killed=0 alive=0 kept=0
  local -a keep=()
  current="$(cat "$CURRENT" 2>/dev/null || true)"
  # The pid file of the stage that `exec`ed into the server holds the *server's*
  # pid, and that stage is usually not the current one any more -- a later
  # `stage` moves the pointer. Killing it would kill the very process this
  # command is running under, so the live server is never a candidate.
  server_pid="$(cat "$HOME_DIR/server.lock" 2>/dev/null || true)"
  live_stamp=""
  for f in "$RUN"/evolve-*-launch.pid; do
    [ -e "$f" ] || continue
    [ -n "$server_pid" ] || break
    [ "$(cat "$f" 2>/dev/null || true)" = "$server_pid" ] || continue
    live_stamp="${f##*/evolve-}"
    live_stamp="${live_stamp%-launch.pid}"
  done

  for f in "$RUN"/evolve-*-launch.pid; do
    [ -e "$f" ] || continue
    p="$(cat "$f" 2>/dev/null || true)"
    stamp="$(basename "$f")"
    stamp="${stamp#evolve-}"
    stamp="${stamp%-launch.pid}"
    [ -n "$p" ] || continue
    tasklist //FI "PID eq $p" //NH 2>/dev/null | grep -q "$p" || continue
    # `same_as_server` first, and not the stamp test: the stamp only says who may take
    # the home *next*, so a later `stage` moves it away from the launcher a server is
    # actually hanging from. See the 实测坑 in this skill's SKILL.md.
    if same_as_server "$p" "$server_pid"; then
      echo "  keep    $stamp (pid $p is the server or the process it hangs from)"
      kept=$((kept + 1))
      continue
    fi
    if [ "$stamp" = "$current" ]; then
      echo "  keep    $stamp (pid $p, current)"
      kept=$((kept + 1))
      continue
    fi
    if taskkill //PID "$p" //T //F >/dev/null 2>&1; then
      echo "  killed  $stamp (pid $p, superseded)"
      killed=$((killed + 1))
    else
      echo "  left    $stamp (pid $p); could not kill it"
      alive=$((alive + 1))
    fi
  done
  echo "waiters: $killed killed, $alive left running, $kept kept"

  local ls lp llauncher
  ls="$(lease_stamp)"
  if [ -d "$LEASE" ]; then
    lp="$(cat "$LEASE/pid" 2>/dev/null || true)"
    llauncher="$(cat "$RUN/evolve-$ls-launch.pid" 2>/dev/null || true)"
    # Not `lease_live`: a stage that is only staged is exactly what clean is for.
    if alive "$lp" || alive "$llauncher"; then
      echo "  lease   stage ${ls:-unknown} (pid ${lp:-?}) is still evolving; kept"
    else
      rm -rf "$LEASE"
      echo "  lease   stage ${ls:-unknown} was abandoned; released"
    fi
  fi

  if [ "$artifacts" = 0 ]; then
    echo "(pass --artifacts to delete the staged files of every stamp but the current one)"
    return 0
  fi

  # The staged binaries are never rewritten in place, and a stamp
  # that is not current can no longer be swapped -- so the copy buys nothing.
  # The current stamp keeps everything: it is the one that may still be
  # launched. So does the stamp the running server came from, whose exe is the
  # image of a live process.
  #
  # One `find -delete` rather than a loop of `rm`: the shells this runs in can
  # have a delete wrapper on PATH that blocks per file, and a cleanup command is
  # the last place that should hang. One process, one pass.
  if [ -z "$current" ]; then
    echo "no evolve-current, so nothing says which stamp is live; not deleting anything"
    return 0
  fi
  # The stamp is followed by a dash in most artifacts and by a dot in the `.txt`
  # report, so both spellings have to be kept.
  keep=( -name "evolve-$current-*" -o -name "evolve-$current.*" )
  if [ -n "$live_stamp" ] && [ "$live_stamp" != "$current" ]; then
    keep+=( -o -name "evolve-$live_stamp-*" -o -name "evolve-$live_stamp.*" )
  fi
  removed=$(find "$RUN" -maxdepth 1 -type f \
    \( -name 'evolve-*-launch.sh' -o -name 'evolve-*-launch.pid' \
       -o -name 'evolve-*-launch.beat' -o -name 'evolve-*-launch.outside' \
       -o -name 'evolve-*-launch.served' \
       -o -name 'evolve-*-launch.log' \
       -o -name 'evolve-*-gongga.exe' -o -name 'evolve-*-server.exe' \
       -o -name 'evolve-*.txt' \) \
    ! \( "${keep[@]}" \) -print -delete 2>/dev/null | wc -l)
  local dir dir_stamp removed_dirs=0
  for dir in "$RUN"/evolve-*; do
    [ -d "$dir" ] || continue
    [ "$dir" = "$LEASE" ] && continue
    dir_stamp="${dir##*/evolve-}"
    case "$dir_stamp" in *[!0-9-]*) continue ;; esac
    [ "$dir_stamp" = "$current" ] && continue
    [ -n "$live_stamp" ] && [ "$dir_stamp" = "$live_stamp" ] && continue
    if rm -rf "$dir" 2>/dev/null; then
      removed_dirs=$((removed_dirs + 1))
    else
      echo "  left    stage $dir_stamp (a staged binary is still held)"
    fi
  done
  echo "artifacts: $removed file(s) removed; $removed_dirs stage directory/directories removed"
}

# Direct execution only: the self-test sources this file to reach write_launcher
# for a generated launcher without paying for a full stage build.
if [ "${BASH_SOURCE[0]}" = "${0}" ]; then
  case "${1:-help}" in
    stage)  shift; cmd_stage "$@" ;;
    launch) shift; cmd_launch "$@" ;;
    swap)   shift; cmd_swap "$@" ;;
    status) cmd_status ;;
    clean)  shift; cmd_clean "$@" ;;
    *)      awk 'NR > 1 { if ($0 !~ /^#/) exit; sub(/^# ?/, ""); print }' "${BASH_SOURCE[0]}"
            exit 1 ;;
  esac
fi
