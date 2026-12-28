#!/usr/bin/env bash
# The content protocol and the personal-over-official checkout, on real repositories
# and a real server.
#
# Three things can lie here, so there are three halves. `scripts/ship.sh` against
# scratch repositories: publish, refuse a protocol drift, and tell an unreachable
# remote apart from a disagreement. A real server against a scratch home whose
# `GONGGA_SHIP_URL` is a scratch repository: what actually landed on disk is the one
# claim no unit of this repository can make, because resolution is a clone, a rebase
# and exact protocol matching over real commits. And the personal branch itself: a commit on `local`
# has to survive an upstream change and still be what the home installs.
#
# Every scenario that starts a server starts its own: "the newest commit changed" is
# a fact about a start, so a shared lifetime would be testing the previous answer.
#
# One line of verdict at the end.
set -uo pipefail

# `--keep` leaves the work directory behind, which is the difference between reading a
# failure and repeating it.
keep=0
[[ "${1:-}" == "--keep" ]] && keep=1

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
# One run, one directory. Much of what this script makes is a git repository with a
# database beside it, and a fixed directory makes two runs of it clear each other's
# -- the symptom is a bare remote that is suddenly not a repository, not a queue.
mkdir -p "$root/.dev"
work=$(mktemp -d "$root/.dev/ship-XXXXXX") || exit 1
pids=""
cleanup() {
  local pid
  for pid in $pids; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 1
  if [[ "$keep" == 1 ]]; then
    echo "note: kept $work (--keep)" >&2
    return 0
  fi
  rm -rf "$work" || echo "note: $work is still held by a process" >&2
}
trap cleanup EXIT

fails=0
started=$(date +%s)

# The protocol this build reads, and one it does not. Every scenario that says
# "content this build can read" means the first number, and every one that says
# "a protocol no build here does" means the second -- so moving the build to a
# newer protocol does not leave a scenario behind asserting the old one.
proto=$(awk -F' = ' '$1 == "protocol" { print $2 }' "$root/crates/server/ship.toml" | sed 's/[[:space:]]*$//')
[[ -n "$proto" ]] || { echo "no protocol in $root/crates/server/ship.toml" >&2; exit 1; }
drift=$((proto + 1))

say() { printf '  %s\n' "$*"; }
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

server_bin="$bin/gongga-server.exe"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server"
# The content checkout whose shapes the scratch repositories are seeded from: the
# submodule, or wherever `GONGGA_SHIP_CONTENT` points -- a linked worktree has no
# submodule of its own. Only read here, never written.
reference="${GONGGA_SHIP_CONTENT:-$root/ship}"
[[ -d "$reference" ]] || {
  echo "no content at $reference: git submodule update --init ship" >&2; exit 1; }

free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }

# The pid a home's lock names, which is the server the supervisor exec'd -- not the
# pid this script launched.
lock_pid() { [[ -f "$1/server.lock" ]] && tr -d '\r\n' < "$1/server.lock" 2>/dev/null; }

# The TOP of every process tree serving THIS home, whatever the run remembers. A start
# is two `gongga-server.exe`: a supervisor, and the server it spawns and would spawn
# again -- so killing the one the lock names brings the other one back, and the tree is
# the only thing that stops a home. Only the command line says which home a tree holds,
# and only the parent chain says which process is its top.
serving_home() {
  local win posix
  win=$(cygpath -w "$1" 2>/dev/null || echo "$1")
  posix=$(cygpath -m "$1" 2>/dev/null || echo "$1")
  powershell -NoProfile -Command \
    "\$all = Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home $posix*' -or \$_.CommandLine -like '*--home $win*' }
     \$byId = @{}; foreach (\$p in \$all) { \$byId[[int]\$p.ProcessId] = \$p }
     foreach (\$p in \$all) {
       \$top = \$p
       while (\$byId.ContainsKey([int]\$top.ParentProcessId)) { \$top = \$byId[[int]\$top.ParentProcessId] }
       \$top.ProcessId
     }" \
    2>/dev/null | tr -d '\r' | sort -u | tr '\n' ' '
}

# Every pid this script started, by the home it serves -- never by image name.
# The directory is this run's own and empty, so nothing of an earlier run is in reach.
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

# ---------------------------------------------------------------- the content ---
# One repository, walked forward the way a real one is: two commits a build can read,
# then one that speaks a protocol no build here does.
seed_content() {
  local repo=$1
  mkdir -p "$repo/config" "$repo/skills/marker" "$repo/python"
  cp "$reference/config/config.toml" "$repo/config/config.toml"
  # The declaration below names a Python surface, and a home refuses a checkout that
  # declares one and has none. The current content keeps that surface under
  # `skills/gongga`; the scratch declaration flattens it to `python`.
  if [[ -d "$reference/skills/gongga" ]]; then
    cp "$reference"/skills/gongga/*.py "$repo/python/"
  else
    printf '%s\n' '# scratch Python surface' >"$repo/python/gongga_skill.py"
  fi
  # The interactive Python project the declaration names: a home refuses a checkout
  # that declares one and has none.
  if [[ -d "$reference/skills/ptc" ]]; then
    cp -r "$reference/skills/ptc" "$repo/ptc"
  else
    mkdir -p "$repo/ptc"
    printf '[project]\nname = "scratch-ptc"\nversion = "0.0.0"\n' >"$repo/ptc/pyproject.toml"
  fi
  git -C "$repo" init -q -b main
}

content_commit() { # repo, protocol, marker text, message
  local repo=$1 protocol=$2 text=$3 message=$4
  cat > "$repo/ship.toml" <<TOML
protocol = $protocol
config = "config/config.toml"
python = "python"
ptc = "ptc"

[skills]
harness = "skills"
TOML
  cat > "$repo/skills/marker/SKILL.md" <<SKILL
---
name: marker
description: what the installed commit said
---

marker $text
SKILL
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$message"
  git -C "$repo" rev-parse HEAD
}

content=$work/content
seed_content "$content"
content_commit "$content" "$proto" "A" "protocol $proto: A" >/dev/null
commit_b=$(content_commit "$content" "$proto" "B" "protocol $proto: B")

remote=$work/remote.git
git clone -q --bare "$content" "$remote" 2>/dev/null
git -C "$content" remote add origin "$remote"
git -C "$content" push -q origin main

# --------------------------------------------------------------- the install ---
start_server() { # home, url, logfile -> prints the pid
  local home=$1 url=$2 log=$3 port pid before
  before=$(lock_pid "$home")
  port=$(free_port)
  GONGGA_SHIP_URL="$url" env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD "$server_bin" --home "$home" --bind "127.0.0.1:$port" --log info \
    >>"$log" 2>&1 &
  for _ in $(seq 1 200); do
    pid=$(lock_pid "$home")
    [[ -n "$pid" && "$pid" != "$before" ]] && break
    sleep 0.2
  done
  pids="$pids $pid"
  printf '%s' "$pid"
}

stop_server() { # launched pid, home
  local launched=$1 home=$2 pid quiet=0
  while [[ $quiet -lt 3 ]]; do
    for pid in $(serving_home "$home"); do
      taskkill //PID "$pid" //T //F >/dev/null 2>&1
      quiet=0
    done
    sleep 0.5
    [[ -z "$(serving_home "$home")" ]] && quiet=$((quiet + 1))
  done
  # The launched pid is the one thing `$!` would have said, and it is already in the
  # tree above -- this is only here for the case where it never became a server.
  [[ -n "$launched" ]] && alive "$launched" && taskkill //PID "$launched" //T //F >/dev/null 2>&1
  [[ -z "$(serving_home "$home")" ]] && return 0
  say "still serving $home: $(serving_home "$home")"
  return 1
}

# An install finishes some time after the lock appears, so every claim about what
# landed waits for the file rather than for a number of seconds.
wait_marker() { # home, expected -> 0 when the marker settles on it
  local home=$1 want=$2 for_=0
  while [[ $for_ -lt 150 ]]; do
    [[ "$(marker "$home")" == "$want" ]] && return 0
    sleep 0.2
    for_=$((for_ + 1))
  done
  return 1
}

wait_log() { # file, text
  local for_=0
  while [[ $for_ -lt 150 ]]; do
    grep -q -- "$2" "$1" 2>/dev/null && return 0
    sleep 0.2
    for_=$((for_ + 1))
  done
  return 1
}

wait_file() { # path
  local for_=0
  while [[ $for_ -lt 150 ]]; do
    [[ -f "$1" ]] && return 0
    sleep 0.2
    for_=$((for_ + 1))
  done
  return 1
}

# What the marker skill says on disk, which is the only thing that proves an install.
marker() { sed -n 's/^marker \(.*\)$/\1/p' "$1/ship/skills/marker/SKILL.md" 2>/dev/null | head -1; }
installed_commit() { git -C "$1/ship" rev-parse HEAD 2>/dev/null | tr -d '\r\n'; }

say "== a fresh home clones the content and installs it"
home=$work/home-1; mkdir -p "$home"; log=$work/home-1.log
pid=$(start_server "$home" "$remote" "$log")
wait_marker "$home" B; rc=$?
ok "the branch's content is installed (marker $(marker "$home"))" $rc
got=$(installed_commit "$home"); [[ "$got" == "$commit_b" ]]; rc=$?
ok "the home pins the commit it installed (${got:0:7})" $rc
[[ -d "$home/ship/.git" ]]; rc=$?
ok "the content is a checkout in the home, not a bare cache" $rc
stop_server "$pid" "$home"

# A personal commit is read where it sits: on top of a commit this build can read.
say "== a personal commit on top is what the home installs, and an upstream change keeps it"
checkout=$home/ship
git -C "$checkout" checkout -q -b local
mkdir -p "$checkout/skills/local-note"
printf -- '---\nname: local-note\ndescription: this machine added it\n---\n\nmine\n' \
  > "$checkout/skills/local-note/SKILL.md"
git -C "$checkout" add -A
git -C "$checkout" commit -q -m "local: a skill only this machine has"
mine=$(git -C "$checkout" rev-parse HEAD)
say "     checkout HEAD: $(git -C "$checkout" rev-parse --abbrev-ref HEAD) $(git -C "$checkout" rev-parse --short HEAD) (personal $(git -C "$checkout" rev-parse --short local 2>/dev/null || echo none))"
log=$work/home-2.log
pid=$(start_server "$home" "$remote" "$log")
wait_file "$home/ship/skills/local-note/SKILL.md"; rc=$?
ok "the personal branch's own skill landed in the home" $rc
stop_server "$pid" "$home"

commit_d=$(content_commit "$content" "$proto" "D" "protocol $proto: D")
git -C "$content" push -q origin main
log=$work/home-3.log
pid=$(start_server "$home" "$remote" "$log")
wait_marker "$home" D; rc=$?
ok "an upstream change arrives (marker $(marker "$home"))" $rc
[[ -f "$home/ship/skills/local-note/SKILL.md" ]]; rc=$?
ok "and the personal skill is still there" $rc
[[ "$(git -C "$checkout" rev-parse --abbrev-ref HEAD)" == local ]]; rc=$?
ok "and the checkout is still on the personal branch" $rc
git -C "$checkout" merge-base --is-ancestor "$commit_d" HEAD; rc=$?
ok "with the personal commit rebased onto the new upstream" $rc
stop_server "$pid" "$home"

say "== a checkout on a newer protocol is reset to the newest commit this build reads"
commit_c=$(content_commit "$content" "$drift" "C" "protocol $drift: C")
git -C "$content" push -q origin main
# A home a newer build left on the newer protocol's commit: tree and branch both
# speak $drift, so validation refuses and the update has to reset it.
high=$work/home-high; mkdir -p "$high"
git clone -q "$remote" "$high/ship" 2>/dev/null
tree_proto=$(sed -n 's/^protocol = //p' "$high/ship/ship.toml" | head -1)
[[ "$tree_proto" == "$drift" ]]; rc=$?
ok "the home starts on a checkout that speaks the newer protocol ($tree_proto)" $rc
log=$work/home-high.log
pid=$(start_server "$high" "$remote" "$log")
wait_log "$log" "the fetched tip speaks another protocol"; rc=$?
ok "the server starts and resets the checkout to its own protocol" $rc
wait_marker "$high" D; rc=$?
ok "the checkout stands on the newest commit of this build's protocol (marker $(marker "$high"))" $rc
got=$(installed_commit "$high"); [[ "$got" == "$commit_d" ]]; rc=$?
ok "with the official branch reset to it (${got:0:7})" $rc
[[ "$(git -C "$high/ship" rev-parse --abbrev-ref HEAD)" == main ]]; rc=$?
ok "and the checkout is on main again" $rc
[[ "$(git -C "$high/ship" rev-parse refs/remotes/origin/main)" == "$commit_c" ]]; rc=$?
ok "while the fetched tip stays the remote's" $rc
stop_server "$pid" "$high"

say "== a personal branch that speaks this protocol is kept when the tip moves on"
log=$work/home-4.log
pid=$(start_server "$home" "$remote" "$log")
wait_log "$log" "the fetched tip speaks another protocol"; rc=$?
ok "the server starts on the personal branch it reads" $rc
wait_marker "$home" D; rc=$?
ok "the personal content is still what the home reads (marker $(marker "$home"))" $rc
[[ "$(git -C "$checkout" rev-parse --abbrev-ref HEAD)" == local ]]; rc=$?
ok "and the checkout stays on the personal branch" $rc
[[ -f "$home/ship/skills/local-note/SKILL.md" ]]; rc=$?
ok "with its own skill still there" $rc
stop_server "$pid" "$home"

say "== a content with no commit this build can read refuses, and says which protocol it speaks"
fresh=$work/content-2; mkdir -p "$fresh"
seed_content "$fresh"
content_commit "$fresh" "$drift" "seven" "protocol $drift only" >/dev/null
remote7=$work/remote7.git
git clone -q --bare "$fresh" "$remote7" 2>/dev/null
home7=$work/home-7; mkdir -p "$home7"; log7=$work/home-7.log
pid=$(start_server "$home7" "$remote7" "$log7")
wait_log "$log7" "content protocol must match exactly"; rc=$?
ok "the server refuses to start and names the protocol" $rc
wait_log "$log7" "speaks protocol $drift"; rc=$?
ok "and names what the content does speak" $rc
stop_server "$pid" "$home7"

say "== a home from an older build clones a checkout and leaves its bare cache alone"
remote8=$work/remote8.git
git clone -q --bare "$remote" "$remote8" 2>/dev/null
git --git-dir="$remote8" update-ref refs/heads/main "$commit_d"
home8=$work/home-8; mkdir -p "$home8"
git clone -q --bare "$remote8" "$home8/ship.git" 2>/dev/null
git --git-dir="$home8/ship.git" fetch -q "$remote8" '+refs/heads/*:refs/heads/ship/*'
log8=$work/home-8.log
pid=$(start_server "$home8" "$remote8" "$log8")
wait_marker "$home8" D; rc=$?
ok "the home installs from a new checkout (marker $(marker "$home8"))" $rc
[[ -d "$home8/ship/.git" && -d "$home8/ship.git" ]]; rc=$?
ok "the old bare cache is not adopted or removed" $rc
stop_server "$pid" "$home8"

say "== update_ship fetches again within one server lifetime"
# SPEC's Filesystem Refresh: content arrives when update_ship is called -- a fetch
# the process already made at startup must not answer a later update.
remote9=$work/remote9.git
git clone -q --bare "$remote8" "$remote9" 2>/dev/null
home9=$work/home-9; mkdir -p "$home9"; log9=$work/home-9.log
pid=$(start_server "$home9" "$remote9" "$log9")
wait_marker "$home9" D; rc=$?
ok "the server starts on D (marker $(marker "$home9"))" $rc
work9=$work/content-9
git clone -q "$remote9" "$work9" 2>/dev/null
commit_e=$(content_commit "$work9" "$proto" "E" "protocol $proto: E")
git -C "$work9" push -q origin main
wait_file "$home9/server.http"; rc=$?
ok "the HTTP door is published" $rc
endpoint=$(tr -d '\r\n' < "$home9/server.http")
key=$(tr -d '\r\n' < "$home9/server.key")
answer=$(curl -s --max-time 60 -X POST "http://$endpoint/cmd" \
  -H "Authorization: Bearer $key" -H 'X-Gongga-Session: ship-selftest' \
  -H 'Content-Type: application/json' -d '{"name":"update_ship","args":{}}')
say "     update_ship: $answer"
printf '%s' "$answer" | grep -q '"ok":true'; rc=$?
ok "update_ship answers ok on the running server" $rc
printf '%s' "$answer" | grep -q "${commit_e:0:10}"; rc=$?
ok "and names the commit it settled (${commit_e:0:10})" $rc
wait_marker "$home9" E; rc=$?
ok "the same server installs the newer commit (marker $(marker "$home9"))" $rc
got=$(installed_commit "$home9"); [[ "$got" == "$commit_e" ]]; rc=$?
ok "the home now pins E (${got:0:7})" $rc
stop_server "$pid" "$home9"

# ------------------------------------------------------------------ the tool ---
# `scripts/ship.sh` reads the manifest, the content manifest, the checkout and the
# branch constants. A copy of those is enough, and it cannot touch this checkout.
say "== scripts/ship.sh: publish, and tell a drift from a silence"
tool=$work/tool
mkdir -p "$tool/scripts" "$tool/crates/server/src"
cp "$root/scripts/ship.sh" "$tool/scripts/ship.sh"
cp "$root/crates/server/ship.toml" "$tool/crates/server/ship.toml"
cp "$root/crates/server/src/fork.rs" "$tool/crates/server/src/fork.rs"
# ship.sh is a front end over publish.sh, so a copy of ship.sh alone has nothing to run.
cp "$root/scripts/publish.sh" "$tool/scripts/publish.sh"
# A repository of its own, all of it readable by this build: the tool's question is
# whether this build can read what it is about to publish, not what some other
# scenario left on the branch.
toolcontent=$work/tool-content
seed_content "$toolcontent"
tool_tip=$(content_commit "$toolcontent" "$proto" "T" "protocol $proto: T")
toolremote=$work/tool-remote.git
git clone -q --bare "$toolcontent" "$toolremote" 2>/dev/null
git -C "$toolcontent" remote add origin "$toolremote"
git -C "$toolcontent" push -q origin main
git clone -q "$toolremote" "$tool/ship" 2>/dev/null
ship() { bash "$tool/scripts/ship.sh" "$@"; }

where=$(bash "$tool/scripts/publish.sh" agents --where)
[[ "$where" == *"path=$tool/gongga-agents"* && "$where" == *"personal="* ]]
ok "agents publishes from the source submodule without a personal branch" $?

git -C "$tool/ship" checkout -q --detach
ship -m "detached: must be refused" >"$work/publish-detached.txt" 2>&1; rc=$?
refused=$rc
[[ $rc == 1 ]]; rc=$?
ok "publishing from a detached source checkout is refused (exit $refused)" $rc
grep -q "source checkout to 'main'" "$work/publish-detached.txt"; rc=$?
ok "and the refusal says to switch the source checkout to main" $rc
git -C "$tool/ship" branch --list local | grep -q .; rc=$?
[[ $rc != 0 ]]; rc=$?
ok "and no local branch was created" $rc
git -C "$tool/ship" switch -q main

ship --check >"$work/check-agree.txt" 2>&1; rc=$?
ok "--check agrees on content this build can read (exit $rc)" $rc

# A home whose `[ship] url` names this path fetches this checkout's branches, so the
# official branch is the content it installs -- an unpublished one is content nobody
# gets. Both manifests still agree, which is exactly why no other question here sees it.
ahead=$work/tool-ahead
git clone -q "$toolremote" "$ahead" 2>/dev/null
printf 'marker published\n' > "$ahead/skills/marker/SKILL.md"
git -C "$ahead" commit -q -am "upstream: the content moves on"
git -C "$ahead" push -q origin main
git -C "$tool/ship" fetch -q origin

ship --check --local >"$work/check-serving-local.txt" 2>&1; rc=$?
[[ $rc == 1 ]]; rc=$?
ok "--check --local refuses an official branch behind the remote as last fetched" $rc
ship --check >"$work/check-serving.txt" 2>&1; rc=$?
[[ $rc == 1 ]]; rc=$?
ok "--check refuses an official branch that is not what is published" $rc
grep -q "STALE refs/heads/main" "$work/check-serving.txt"; rc=$?
ok "and names the branch a home would read" $rc

# The repair is the fetch a publish does for itself, not a rewrite of the branch.
git -C "$tool/ship" pull -q --ff-only origin main
ship --check >"$work/check-serving-fixed.txt" 2>&1; rc=$?
ok "fetching that branch into place settles it (exit $rc)" $rc

ship --push-main >"$work/check-pushmain.txt" 2>&1; rc=$?
[[ $rc == 2 ]]; rc=$?
ok "--push-main is refused as usage, not silently accepted" $rc

sed -i "s/^protocol = $proto$/protocol = $drift/" "$tool/ship/ship.toml"
ship --check >"$work/check-drift.txt" 2>&1; rc=$?
[[ $rc == 1 ]]; rc=$?
ok "--check refuses content that speaks a protocol this build cannot read" $rc
grep -q "speaks protocol $drift; this build reads $proto" "$work/check-drift.txt"; rc=$?
ok "and says which number is whose" $rc
git -C "$tool/ship" checkout -q -- ship.toml

# The refusal is the tool's own answer, before anything is pushed.
GONGGA_SHIP_REMOTE="$work/no-such-remote.git" ship --check >"$work/check-silent.txt" 2>&1; rc=$?
[[ $rc == 3 ]]; rc=$?
ok "a remote that does not answer is 3, not a disagreement" $rc

ship -m "protocol $proto: this machine's marker" >"$work/publish.txt" 2>&1; rc=$?
ok "publishing content succeeds (exit $rc)" $rc
here=$(git -C "$tool/ship" rev-parse HEAD); there=$(git -C "$toolremote" rev-parse main)
[[ "$here" == "$there" ]]; rc=$?
ok "the published commit is the official tip" $rc

# Publishing is a rebase first: a commit pushed elsewhere has to be walked over, not
# fought with, and the source commit ends up on top of it.
other=$work/tool-other
git clone -q "$toolremote" "$other" 2>/dev/null
printf 'marker upstream\n' > "$other/skills/marker/SKILL.md"
git -C "$other" commit -q -am "upstream moved the marker"
git -C "$other" push -q origin main
upstream=$(git -C "$toolremote" rev-parse main)
printf 'only this source checkout\n' > "$tool/ship/source.md"
ship -m "source: a file from this checkout" >"$work/publish-2.txt" 2>&1; rc=$?
ok "a source commit publishes on top of a newer official one (exit $rc)" $rc
git -C "$tool/ship" merge-base --is-ancestor "$upstream" HEAD; rc=$?
ok "and the official commit it walked over is an ancestor of it" $rc
ship --check >"$work/check-after.txt" 2>&1; rc=$?
ok "and the result still reads as this build's protocol (exit $rc)" $rc

# ---------------------------------------------------------------- the verdict ---
if [[ $fails != 0 ]]; then
  for report in "$work"/*.txt; do
    [[ -f "$report" ]] || continue
    say "-- ${report##*/}"
    sed 's/^/     /' "$report" | tail -8
  done
  for report in "$work"/*.log; do
    [[ -f "$report" ]] || continue
    say "-- ${report##*/}"
    sed 's/\x1b\[[0-9;]*m//g' "$report" | grep -Ei 'shipped content|warn|error|refus|adopted' | tail -6 | sed 's/^/     /'
  done
fi
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
elapsed=$(($(date +%s) - started))
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · ship-protocol · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL %s · %ss · ship-protocol · %s\n' "$fails" "$elapsed" "$sha"
fi
exit $((fails > 0))
