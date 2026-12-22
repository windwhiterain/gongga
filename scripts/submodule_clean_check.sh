#!/usr/bin/env bash
# Refuse a parent-repo commit while an installed checkout has local edits.
#
# Invariant: source submodules are not installation copies. Their work in progress is
# independent of this gate; only the home's content checkout and the community checkout
# can make the installed tree differ from its recorded commit. A checkout that is not
# installed is skipped.
set -uo pipefail
export GIT_OPTIONAL_LOCKS=0

failed=0

check_checkout() {
  local label=$1 path=$2 status code
  [[ -d "$path/.git" || -f "$path/.git" ]] || return 0
  status=$(env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE -u GIT_OBJECT_DIRECTORY \
    -u GIT_PREFIX git -C "$path" status --porcelain --untracked-files=normal 2>&1)
  code=$?
  if (( code != 0 )); then
    printf '%s: cannot read git status\n%s\n' "$label" "$status" >&2
    failed=1
  elif [[ -n $status ]]; then
    printf '%s has uncommitted changes:\n%s\n' "$label" "$status" >&2
    failed=1
  fi
}

user_home=${HOME:-.}
gongga_home=${GONGGA_HOME:-$user_home/.gongga}
agents_home=${GONGGA_AGENTS_HOME:-$user_home/.agents}
agents_dir=${GONGGA_AGENTS_DIR:-$agents_home/gongga-agents}

check_checkout "installed ship" "$gongga_home/ship"
check_checkout "installed gongga-agents" "$agents_dir"

if (( failed != 0 )); then
  cat >&2 <<'WHY'

Commit or remove the installed checkout changes first. These checkouts are read in
place, so their uncommitted working trees are what the running installation sees.
WHY
fi

exit "$failed"
