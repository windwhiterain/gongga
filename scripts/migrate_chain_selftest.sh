#!/usr/bin/env bash
# Contract tests for scripts/migrate_chain_check.sh, the gate that refuses a VERSION
# raise whose migrator steps are not committed on ship's HEAD.
#
# Regression pinned here: an evolve stage compiled a dirty tree with VERSION=22 while
# migrate/21-to-22.py existed only as an untracked ship file. The pre-commit gate
# never fired because no commit happened, and the stage had no gate, so the successor
# died in bring_forward after the old server was cancelled. The "untracked file is not
# a committed step" case keeps that exact shape red.
#
# Every fixture is a pair of local git repositories (the source root and ship/ inside
# it) under this worktree's .dev; nothing touches a real home or the network. One
# verdict line at the end; -v keeps the scratch.
set -uo pipefail

unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_PREFIX 2>/dev/null || true

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
check="$root/scripts/migrate_chain_check.sh"
verbose=${1:-}
started=$(date +%s)

scratch="$root/.dev/migrate-chain-selftest-$$"
rm -rf "$scratch"
mkdir -p "$scratch"

fails=0
ok() { # <name> <expected exit> <actual exit>
  local name=$1 expected=$2 actual=$3
  if [[ $actual == "$expected" ]]; then
    printf '  ok   %s\n' "$name"
  else
    printf '  FAIL %s (want exit %s, got %s)\n' "$name" "$expected" "$actual"
    fails=$((fails + 1))
  fi
}

stderr_has() { # <substring>
  grep -q "$1" "$scratch/last.err"
}

# A source repository with VERSION=21 committed and its own ship git checkout whose
# HEAD carries an unrelated commit, so `cat-file -e HEAD:<missing step>` can answer.
new_case() { # <name>
  local case_dir="$scratch/$1"
  mkdir -p "$case_dir/crates/server/src" "$case_dir/ship/migrate"
  git -C "$case_dir" -c init.defaultBranch=main init -q
  git -C "$case_dir" config user.email selftest@gongga.local
  git -C "$case_dir" config user.name gongga-selftest
  printf 'pub const VERSION: u32 = 21;\n' > "$case_dir/crates/server/src/migrate.rs"
  git -C "$case_dir" add crates/server/src/migrate.rs
  git -C "$case_dir" commit -qm "base VERSION 21"
  git -C "$case_dir/ship" -c init.defaultBranch=main init -q
  git -C "$case_dir/ship" config user.email selftest@gongga.local
  git -C "$case_dir/ship" config user.name gongga-selftest
  printf '# ship content head without migrators\n' > "$case_dir/ship/README.md"
  git -C "$case_dir/ship" add README.md
  git -C "$case_dir/ship" commit -qm "content head without migrators"
  printf '%s' "$case_dir"
}

raise_to() { # <case_dir> <version>
  printf 'pub const VERSION: u32 = %s;\n' "$2" > "$1/crates/server/src/migrate.rs"
}

commit_step() { # <case_dir> <from> <to>
  local name="$2-to-$3.py"
  printf '# migrator %s -> %s\n' "$2" "$3" > "$1/ship/migrate/$name"
  git -C "$1/ship" add "migrate/$name"
  git -C "$1/ship" commit -qm "migrate: $name"
}

run_gate() { # <case_dir> [--staged]
  local case_dir=$1 mode=${2:-}
  if [[ $mode == --staged ]]; then
    bash "$check" --root "$case_dir" --staged >/dev/null 2>"$scratch/last.err"
  else
    bash "$check" --root "$case_dir" >/dev/null 2>"$scratch/last.err"
  fi
  printf '%s' "$?"
}

# 1. No VERSION raise: the gate passes without looking at any step.
case_dir=$(new_case clean-at-21)
actual=$(run_gate "$case_dir")
ok "worktree unchanged at VERSION 21 passes" 0 "$actual"

# 2. A raise with the step absent from ship HEAD is refused and names the step.
case_dir=$(new_case bump-missing)
raise_to "$case_dir" 22
actual=$(run_gate "$case_dir")
ok "worktree VERSION 22 without the committed step fails" 1 "$actual"
stderr_has "migrate/21-to-22.py"
ok "the refusal names the missing step" 0 "$?"

# 3. The regression: the step exists in ship/ as an untracked file. A home fetches
#    commits, so the file must not count and the stage gate has to stay red.
case_dir=$(new_case untracked-step)
raise_to "$case_dir" 22
printf '# untracked migrator\n' > "$case_dir/ship/migrate/21-to-22.py"
actual=$(run_gate "$case_dir")
ok "an untracked step file still fails" 1 "$actual"
stderr_has "untracked file under ship/migrate"
ok "the refusal explains why an untracked file is insufficient" 0 "$?"

# 4. The same shape goes green once the step is committed on ship HEAD.
case_dir=$(new_case committed-step)
raise_to "$case_dir" 22
commit_step "$case_dir" 21 22
actual=$(run_gate "$case_dir")
ok "VERSION 22 with the step committed on ship HEAD passes" 0 "$actual"

# 5. --staged ignores a bump that lives only in the working tree.
case_dir=$(new_case staged-unstaged-bump)
raise_to "$case_dir" 22
actual=$(run_gate "$case_dir" --staged)
ok "--staged skips a bump that was not staged" 0 "$actual"

# 6. --staged judges the index and keeps the pre-commit wording.
case_dir=$(new_case staged-missing)
raise_to "$case_dir" 22
git -C "$case_dir" add crates/server/src/migrate.rs
actual=$(run_gate "$case_dir" --staged)
ok "--staged refuses a staged bump with no committed step" 1 "$actual"
stderr_has "^pre-commit: VERSION rose to 22"
ok "the staged refusal keeps the pre-commit prefix" 0 "$?"

# 7. --staged goes green when the staged bump and the committed step agree.
case_dir=$(new_case staged-complete)
raise_to "$case_dir" 22
git -C "$case_dir" add crates/server/src/migrate.rs
commit_step "$case_dir" 21 22
actual=$(run_gate "$case_dir" --staged)
ok "--staged passes a staged bump with the committed step" 0 "$actual"

# 8. A two-step raise names the one missing link, not just the final step.
case_dir=$(new_case two-step-gap)
raise_to "$case_dir" 23
commit_step "$case_dir" 21 22
actual=$(run_gate "$case_dir")
ok "VERSION 23 with only the first step committed fails" 1 "$actual"
stderr_has "migrate/22-to-23.py"
ok "the refusal names the missing second step" 0 "$?"

cleanup() {
  [[ $verbose == -v ]] || rm -rf "$scratch"
}
trap cleanup EXIT

elapsed=$(( $(date +%s) - started ))
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · %s check(s) red · %ss · %s\n' "$fails" "$elapsed" "$sha"
fi
[[ $fails == 0 ]]
