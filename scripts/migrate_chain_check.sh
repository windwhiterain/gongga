#!/usr/bin/env bash
# Refuse a VERSION raise whose migrator chain is not committed on the content HEAD.
#
# Invariant
#
# Raising VERSION makes every older home's start depend on a migrator being
# fetchable: bring_forward() stops the server when a step cannot be found. The step
# lives in the ship/ submodule, and a home fetches commits, never this working tree,
# so an untracked file under ship/migrate/ cannot reach it. The change that raises
# VERSION must therefore see every step already committed on the content HEAD.
#
# Two callers, one chain:
#
#   --staged   the pre-commit gate. It evaluates the index the commit writes: old is
#              HEAD's VERSION, new is the staged VERSION, and a commit that does not
#              stage migrate.rs is not evaluated.
#   (default)  the evolve stage gate and the manual verification list. It evaluates
#              the working tree a dirty build actually compiles, against HEAD's
#              VERSION. evolve stage builds uncommitted trees and never runs a commit
#              hook, so without this mode the gate misses the riskiest deploy path.
#
# The check is local: it reads the ship checkout's own HEAD and never the network.
set -uo pipefail

root=""
staged=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --staged)
      staged=1
      shift
      ;;
    --root)
      [[ $# -ge 2 ]] || { echo "migrate-chain-check: --root needs a directory" >&2; exit 2; }
      root="$2"
      shift 2
      ;;
    *)
      echo "migrate-chain-check: unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z $root ]]; then
  root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
fi
cd "$root" || { echo "migrate-chain-check: cannot enter $root" >&2; exit 2; }

migrate_rs=crates/server/src/migrate.rs

# A clone without its submodules has no content to disagree with yet.
if [[ ! -d ship/.git && ! -f ship/.git ]]; then
  exit 0
fi

version_of() { sed -n 's/^pub const VERSION: u32 = \([0-9][0-9]*\);$/\1/p' | head -1; }

if (( staged )); then
  # The hook fires only for a commit that stages the file; an unrelated commit keeps
  # its pre-commit cost at one git diff.
  if ! git diff --cached --name-only | grep -qxE 'crates/server/src/migrate\.rs'; then
    exit 0
  fi
  old=$(git show "HEAD:$migrate_rs" 2>/dev/null | version_of || true)
  new=$(git show ":$migrate_rs" 2>/dev/null | version_of || true)
  prefix="pre-commit"
else
  old=$(git show "HEAD:$migrate_rs" 2>/dev/null | version_of || true)
  if [[ -f $migrate_rs ]]; then
    new=$(version_of < "$migrate_rs")
  else
    new=""
  fi
  prefix="migrate-chain-check"
fi

# An unreadable or unchanged pair has no chain to judge.
if [[ -z $old || -z $new ]] || (( 10#$new <= 10#$old )); then
  exit 0
fi

missing=""
for ((step = 10#$old; step < 10#$new; step++)); do
  path="migrate/${step}-to-$((step + 1)).py"
  # The cleared GIT_* variables keep the submodule's own index: inherited from the
  # parent commit, GIT_INDEX_FILE would make `git -C ship` read the parent's state.
  if ! env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE -u GIT_OBJECT_DIRECTORY \
      -u GIT_PREFIX git -C ship cat-file -e "HEAD:$path" 2>/dev/null; then
    missing+="      $path"$'\n'
  fi
done

if [[ -z $missing ]]; then
  exit 0
fi

printf '%s: VERSION rose to %s, but the content HEAD has no:\n%s' "$prefix" "$new" "$missing" >&2
if (( staged )); then
  cat >&2 <<'WHY'

  bring_forward() runs before the database is opened and refuses to start the
  server if a step cannot be fetched. Publishing the build first leaves a window
  where a machine with this build and an old home cannot start at all.

  Publish the step before committing the bump:

      scripts/ship.sh -m "migrate: move the head into fixed slots"

  A content change that does not move VERSION needs none of this.
WHY
else
  cat >&2 <<'WHY'

  evolve builds the working tree, including an uncommitted VERSION bump, and no
  commit hook runs on that path. A successor missing a migrator dies in
  bring_forward before the old server is cancelled, leaving the home unserved.

  Commit the step in ship/ and publish it before staging the evolution:

      scripts/ship.sh -m "migrate: move the head into fixed slots"

  An untracked file under ship/migrate/ is not enough: a home's ship checkout
  fetches commits, not this working tree. A change that does not move VERSION
  needs none of this.
WHY
fi
exit 1
