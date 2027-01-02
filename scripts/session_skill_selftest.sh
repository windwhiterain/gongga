#!/usr/bin/env bash
# SPEC's session skill namespace, on real processes: `import_skill`/`del_skill`
# rows, the session layer of the one walk, shadowing an installed name in one
# session only, the row's delta carrying the imports, persistence across a
# restart, and the 20-to-21 migration on a real .db.
#
# Scenario table (one server lifecycle, then a restart, then a migrated copy):
#   scenario                        | args                                   | expected
#   import a package skill          | path=<probe>/echo-probe                | ok, bucket session
#   the row is stored               | sqlite sessions.skills                 | the import JSON
#   ls the session layer            | ls_skill session, session=probe        | the echo-probe row
#   call the import                 | skill=echo-probe name=ping word=hi     | the package's own answer
#   alias on import                 | path=<probe>/echo-probe name=aliased   | ok, name aliased
#   call the alias                  | skill=aliased name=ping                | the package's own answer
#   re-import states it again       | echo-probe -> <probe>/echo-two         | the new path answers
#   shadow an installed name        | path=<probe>/shadow (name gongga)| session row first
#   the shadow runs                 | skill=gongga name=marker         | the imported marker
#   another session is untouched    | ls_skill gongga, session=plain   | harness row only
#   a prose-only import is accepted | path=<probe>/prose-only                | ok; the call refuses it
#   no SKILL.md is refused          | path=<probe>/not-a-skill               | refusal, no row
#   del_skill removes one           | name=aliased                           | ok; the call refuses
#   del_skill of a stranger refuses | name=never-imported                    | refusal
#   restart keeps the imports       | ls_skill session, session=probe        | the rows survive
#   migration adds the column       | a version-20 copy without skills       | this build's version, column back
#
# One line of verdict at the end; `-v` prints each command's answer.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="${SESSION_SKILL_SELFTEST_BIN:-$root/target/debug}"
work="$root/.dev/selftest"
home="$work/session-skill-home"
mhome="$work/session-skill-migrate"
log="$work/session-skill.log"
mlog="$work/session-skill-migrate.log"
verbose=${1:-}
began=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

[[ -x "$bin/gongga-server.exe" || -x "$bin/gongga-server" ]] || {
  echo "build first: cargo build" >&2; exit 1; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
child_pid() { tr -d '\r\n' < "$1/server.lock" 2>/dev/null; }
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
wait_http() { for _ in $(seq 1 150); do dial_ready "${1##*:}" && return 0; sleep 0.2; done; return 1; }
# Every process serving THIS home, whatever the run remembers: the home has several
# spellings, and matching one of them finds nothing.
serving_home() {
  local h=$1 win posix
  win=$(cygpath -w "$h" 2>/dev/null || echo "$h")
  posix=$(cygpath -m "$h" 2>/dev/null || echo "$h")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' -or \$_.CommandLine -like '*--home *$h*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

# The watchdog is the server's parent and restarts a server that dies without
# saying why: a clean stop takes the watchdog's tree first, by pid, never by name.
watchdog_of() { # pid -> its parent pid, only when that parent is a gongga process
  powershell -NoProfile -Command \
    "\$p = Get-CimInstance Win32_Process -Filter \"ProcessId=$1\"; \$q = Get-CimInstance Win32_Process -Filter \"ProcessId=\$(\$p.ParentProcessId)\"; if (\$q.Name -like 'gongga*') { \$q.ProcessId }" \
    2>/dev/null | tr -d '\r'
}
kill_home() { # home -- every process serving it, watchdog trees first
  local h=$1 pid parent
  for pid in $(serving_home "$h"); do
    parent=$(watchdog_of "$pid")
    if [[ -n "$parent" ]] && alive "$parent"; then
      taskkill //PID "$parent" //T //F >/dev/null 2>&1
    fi
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  for _ in $(seq 1 50); do
    [[ -z "$(serving_home "$h" | tr -d ' ')" ]] && return 0
    sleep 0.2
  done
  return 1
}

port=$(free_port)
mport=$(free_port)
server_pid=""; mserver_pid=""
cleanup() {
  kill_home "$home"
  kill_home "$mhome"
  for pid in "$server_pid" "$mserver_pid"; do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  sleep 1
  rm -rf "$home" "$mhome" "$work/session-skill-probes" || echo "note: a home is still held by a process" >&2
}
trap cleanup EXIT

for h in "$home" "$mhome"; do
  left=$(serving_home "$h")
  if [[ -n "${left// /}" ]]; then
    echo "a previous run left $(echo $left) serving $h; stopping it" >&2
    for pid in $left; do taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
    sleep 2
  fi
done
rm -rf "$home" "$mhome" "$work/session-skill-probes"
mkdir -p "$home" "$work/session-skill-probes"
cp -r "$root/ship" "$home/ship" 2>/dev/null
: > "$log"

# The probe skills: one package, a second package for re-import, a shadow of an
# installed name, a prose-only directory, and a directory that is no skill.
probes="$work/session-skill-probes"
mkdir -p "$probes/echo-probe" "$probes/echo-two" "$probes/shadow" "$probes/prose-only" "$probes/not-a-skill"
cat > "$probes/echo-probe/SKILL.md" <<'MD'
---
name: echo-probe
description: a probe package that hears a word
---
# echo-probe
MD
cat > "$probes/echo-probe/__init__.py" <<'PY'
def ping(word="pong"):
    return {"heard": word}
PY
cat > "$probes/echo-two/SKILL.md" <<'MD'
---
name: echo-probe
description: the second path the re-import states
---
# echo-two
MD
cat > "$probes/echo-two/__init__.py" <<'PY'
def ping(word="pong"):
    return {"heard": "two:" + word}
PY
cat > "$probes/shadow/SKILL.md" <<'MD'
---
name: gongga
description: an imported shadow of the installed name
---
# shadow
MD
cat > "$probes/shadow/__init__.py" <<'PY'
def marker():
    return {"from": "imported"}
PY
cat > "$probes/prose-only/SKILL.md" <<'MD'
---
name: prose-only
description: a skill with no package
---
# prose-only
MD
printf 'not a skill\n' > "$probes/not-a-skill/README.md"

# One model in the roster so a session resolves; no turn runs, so nothing dials it.
cat > "$work/session-skill-roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
TOML
export GONGGA_PROVIDERS_CATALOG="$work/session-skill-roster.toml"
export FAKE_API_KEY=sk-fake

start_server() { # home port log
  rm -f "$1/server.http"
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD -u GONGGA_SHIP_URL \
    GONGGA_SHIP_URL="$(native "$1/ship")" \
    "$bin/gongga-server.exe" --home "$1" --bind "127.0.0.1:$2" --log info >>"$3" 2>&1 &
  for _ in $(seq 1 150); do [[ -s "$1/server.lock" ]] && break; sleep 0.2; done
  for _ in $(seq 1 150); do [[ -s "$1/server.http" ]] && break; sleep 0.2; done
  http_endpoint=$(tr -d '\r\n' < "$1/server.http" 2>/dev/null || true)
  [[ -n "$http_endpoint" ]] || return 1
  export GONGGA_HTTP="$http_endpoint"
  wait_http "$http_endpoint"
}

start_server "$home" "$port" "$log" || { echo "the server never listened on 127.0.0.1:$port" >&2; exit 1; }
server_pid=$(child_pid "$home")
cli=("$home/bin/gongga-cli" --home "$home" --server "$http_endpoint")
answer() {
  local out
  printf '== %s\n' "$1" >&2
  out=$("${cli[@]}" "$2" 2>&1)
  [[ "$verbose" == "-v" ]] && printf '%s\n' "$out" >&2
  printf '%s' "$out"
}
# The CLI carries a string answer escaped inside its JSON envelope; a list check
# reads the document, not the escaping.
plain() { printf '%s' "$1" | tr -d '\\'; }

pn=$(native "$probes")
wn=$(native "$work")
created=$(answer create-probe '{"name":"set_session","args":{"id":"probe","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$wn"'"}}}}')
[[ "$created" == *'"ok":true'* ]]; ok "a session is created" $?
created=$(answer create-plain '{"name":"set_session","args":{"id":"plain","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$wn"'"}}}}')
[[ "$created" == *'"ok":true'* ]]; ok "a second session is created" $?

imported=$(answer import '{"name":"import_skill","args":{"path":"'"$pn"'/echo-probe","session":"probe"}}')
[[ "$imported" == *'"ok":true'* && "$imported" == *'"bucket":"session"'* ]]; ok "import_skill stores the session row" $?

stored=$("$root/scripts/uv-python.sh" - "$home" <<'INNER'
import sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}/gongga.db?mode=ro", uri=True)
row = c.execute("select skills from sessions where name='probe'").fetchone()
print(row[0] if row and row[0] else "")
INNER
)
[[ "$stored" == *'echo-probe'* ]]; ok "the import is stored in the session row" $?

listed=$(plain "$(answer ls-layer '{"name":"ls_skill","args":{"path":"session","session":"probe"}}')")
[[ "$listed" == *'"name":"echo-probe"'* && "$listed" == *'"bucket":"session"'* ]]; ok "ls_skill session lists the import" $?

called=$(answer call '{"name":"ping","skill":"echo-probe","args":{"word":"hi","session":"probe"}}')
[[ "$called" == *'"ok":true'* && "$called" == *'hi'* ]]; ok "the import answers a skill call" $?

aliased=$(answer alias '{"name":"import_skill","args":{"path":"'"$pn"'/echo-probe","name":"aliased","session":"probe"}}')
[[ "$aliased" == *'"ok":true'* && "$aliased" == *'"name":"aliased"'* ]]; ok "an alias is the address" $?
called=$(answer call-alias '{"name":"ping","skill":"aliased","args":{"word":"yo","session":"probe"}}')
[[ "$called" == *'"ok":true'* && "$called" == *'yo'* ]]; ok "the alias answers" $?

again=$(answer reimport '{"name":"import_skill","args":{"path":"'"$pn"'/echo-two","session":"probe"}}')
[[ "$again" == *'"ok":true'* ]]; ok "a second import of the name states it again" $?
called=$(answer call-again '{"name":"ping","skill":"echo-probe","args":{"word":"hi","session":"probe"}}')
[[ "$called" == *'two:hi'* ]]; ok "the new path is the one that answers" $?

shadow=$(answer shadow '{"name":"import_skill","args":{"path":"'"$pn"'/shadow","session":"probe"}}')
[[ "$shadow" == *'"ok":true'* && "$shadow" == *'"name":"gongga"'* ]]; ok "an installed name can be shadowed" $?
listed=$(plain "$(answer ls-shadow '{"name":"ls_skill","args":{"path":"gongga","session":"probe"}}')")
first=$(printf '%s' "$listed" | grep -o '"bucket":"[a-z]*"' | head -1)
[[ "$first" == '"bucket":"session"' ]]; ok "the session row is the nearer one" $?
called=$(answer call-shadow '{"name":"marker","skill":"gongga","args":{"session":"probe"}}')
[[ "$called" == *'"ok":true'* && "$called" == *'imported'* ]]; ok "the shadow runs, not the installed skill" $?
listed=$(plain "$(answer ls-plain '{"name":"ls_skill","args":{"path":"gongga","session":"plain"}}')")
[[ "$listed" == *'"bucket":"harness"'* && "$listed" != *'"bucket":"session"'* ]]; ok "another session never sees the import" $?

prose=$(answer prose '{"name":"import_skill","args":{"path":"'"$pn"'/prose-only","session":"probe"}}')
[[ "$prose" == *'"ok":true'* ]]; ok "a prose-only directory imports" $?
called=$(answer call-prose '{"name":"anything","skill":"prose-only","args":{"session":"probe"}}')
[[ "$called" == *'"ok":false'* && "$called" == *'Python call'* ]]; ok "the call refuses it with the one sentence" $?

refused=$(answer no-skill '{"name":"import_skill","args":{"path":"'"$pn"'/not-a-skill","session":"probe"}}')
[[ "$refused" == *'"ok":false'* && "$refused" == *'SKILL.md'* ]]; ok "a directory without SKILL.md is refused" $?

removed=$(answer del '{"name":"del_skill","args":{"name":"aliased","session":"probe"}}')
[[ "$removed" == *'"ok":true'* ]]; ok "del_skill removes the import" $?
called=$(answer call-gone '{"name":"ping","skill":"aliased","args":{"session":"probe"}}')
[[ "$called" == *'"ok":false'* && "$called" == *'no skill is'* ]]; ok "the removed name answers no more" $?
refused=$(answer del-stranger '{"name":"del_skill","args":{"name":"never-imported","session":"probe"}}')
[[ "$refused" == *'"ok":false'* ]]; ok "del_skill of a stranger is refused" $?

# Restart: the rows are the record, so a new process reads the same namespace.
kill_home "$home" || { echo "the server would not stop for the restart" >&2; exit 1; }
: > "$log"
start_server "$home" "$port" "$log" || { echo "the server never came back on 127.0.0.1:$port" >&2; exit 1; }
server_pid=$(child_pid "$home")
cli=("$home/bin/gongga-cli" --home "$home" --server "$http_endpoint")
listed=$(plain "$(answer ls-restart '{"name":"ls_skill","args":{"path":"session","session":"probe"}}')")
[[ "$listed" == *'"name":"echo-probe"'* && "$listed" == *'"name":"gongga"'* && "$listed" != *'"name":"aliased"'* ]]
ok "a restart reads the imports back from the rows" $?

# Migration: a version-20 home whose sessions table has no skills column is brought
# to this build's version, and the 20-to-21 step puts the column back.
kill_home "$home" || { echo "the server would not stop for the migration copy" >&2; exit 1; }
current=$(tr -d '\r\n' < "$home/version")
cp -r "$home" "$mhome"
"$root/scripts/uv-python.sh" - "$mhome" <<'INNER'
import sqlite3, sys
from pathlib import Path
home = Path(sys.argv[1])
c = sqlite3.connect(home / "gongga.db")
with c:
    c.execute("ALTER TABLE sessions DROP COLUMN skills")
c.close()
(home / "version").write_text("20\n")
INNER
start_server "$mhome" "$mport" "$mlog" || { echo "the migrated server never listened on 127.0.0.1:$mport" >&2; exit 1; }
mserver_pid=$(child_pid "$mhome")
"$root/scripts/uv-python.sh" - "$mhome" "$current" <<'INNER'
import sqlite3, sys
from pathlib import Path
home = Path(sys.argv[1])
assert (home / "version").read_text().strip() == sys.argv[2], "the version did not move"
c = sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True)
cols = {row[1] for row in c.execute("pragma table_info(sessions)")}
assert "skills" in cols, "the migrator did not add the column"
INNER
ok "the 20-to-21 migrator adds sessions.skills on a real home" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(( $(date +%s) - began ))
mkdir -p "$root/.dev/verify"
"$root/scripts/uv-python.sh" - "$root/.dev/verify/$sha-session-skill.json" "$sha" "$elapsed" "$fails" <<'INNER' 2>/dev/null || true
import json, sys
path, sha, elapsed, fails = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
json.dump({
    "area": "session-skill", "sha": sha, "elapsed_s": elapsed,
    "fails": fails, "verdict": "PASS" if fails == 0 else "FAIL",
    "commands": ["cargo build", "bash scripts/session_skill_selftest.sh"],
    "scenarios": "import/ls/call/alias/re-import/shadow/isolation/prose/refusal/del/restart/migration",
    "invalid_when": "the skill walk, the sessions.skills column or the 20-to-21 migrator changes",
}, open(path, "w"), indent=2)
INNER
if [[ $fails == 0 ]]; then
  printf 'PASS · session-skill · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · session-skill · %d scenario(s) · %ss · %s\n' "$fails" "$elapsed" "$sha"; exit 1
fi