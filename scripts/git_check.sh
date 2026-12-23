#!/usr/bin/env bash
# Check the source checkout's git shape without consulting its submodules.
#
#   scripts/git_check.sh     # 0 the source checkout is allowed, 1 it is not
#
# Invariant: content and community checkouts have their own publish flows. This
# gate must work in a fresh worktree where those submodules are not initialized.
#
# Read-only: nothing is fetched, nothing is written, and no remote is asked. The
# git call names its git dir and work tree through `publish.sh source --state`,
# so an unreadable `.git` cannot make git answer for the repository above it.
set -uo pipefail

export GIT_OPTIONAL_LOCKS=0

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
publish="$root/scripts/publish.sh"

field_of() { printf '%s\n' "$1" | sed -n "s/^$2=//p" | head -1; }

where=$(bash "$publish" source --where 2>/dev/null)
if [[ -z $where ]]; then
  printf 'source   unknown repository\n'
  printf 'FAIL 1\n'
  exit 1
fi
if ! state=$(bash "$publish" source --state 2>&1); then
  printf 'source   not readable: %s\n' "$(printf '%s' "$state" | tr '\n' ' ' | tr -s ' ' | sed 's/^ //')"
  printf 'FAIL 1\n'
  exit 1
fi

official=$(field_of "$where" official)
remote=$(field_of "$where" remote)
path=$(field_of "$state" path)
branch=$(field_of "$state" branch)
ahead=$(field_of "$state" ahead)
behind=$(field_of "$state" behind)
hooks=$(field_of "$state" hooks)
dirty=$(field_of "$state" dirty)
conflicts=$(field_of "$state" conflicts)
origin=$(field_of "$state" origin)

why=""
if [[ $branch == detached ]]; then
  why="detached; switch the source checkout to $official"
else
  case "$branch" in
    "$official" | */*) ;;
    *) why="'$branch' is neither $official nor a named branch" ;;
  esac
fi

if [[ -z $why && $conflicts != 0 ]]; then
  why="$conflicts conflicted path(s) left in the tree"
fi
if [[ -z $why && $hooks != scripts/hooks ]]; then
  why="core.hooksPath is $hooks, want scripts/hooks"
fi
if [[ -z $why ]]; then
  case "$origin" in
    *gongga-ship* | *gongga-agents*)
      why="origin is $origin: that is another checkout's upstream" ;;
  esac
fi

if [[ -n $why ]]; then
  printf 'source   branch=%-20s vs %s/%s +%s/-%s  hooks=%s  dirty=%s  %s\n' \
    "$branch" "$remote" "$official" "$ahead" "$behind" "$hooks" "$dirty" "$why"
  printf '         at %s\n' "$path"
  printf 'FAIL 1\n'
  exit 1
fi

printf 'source   branch=%-20s vs %s/%s +%s/-%s  hooks=%s  dirty=%s  ok\n' \
  "$branch" "$remote" "$official" "$ahead" "$behind" "$hooks" "$dirty"
printf 'PASS\n'
