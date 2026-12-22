#!/usr/bin/env bash
# Refuse a parent-repo commit while an installed source checkout has local edits.
set -uo pipefail

root=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$root" || exit 0

failed=0
for submodule in ship gongga-agents; do
  [[ -d "$submodule/.git" || -f "$submodule/.git" ]] || continue
  status=$(env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE -u GIT_OBJECT_DIRECTORY \
    -u GIT_PREFIX git -C "$submodule" status --porcelain --untracked-files=normal 2>&1)
  code=$?
  if (( code != 0 )); then
    printf '%s: cannot read git status\n%s\n' "$submodule" "$status" >&2
    failed=1
  elif [[ -n "$status" ]]; then
    printf '%s has uncommitted changes:\n%s\n' "$submodule" "$status" >&2
    failed=1
  fi
done

if (( failed != 0 )); then
  cat >&2 <<'WHY'

Commit or remove the submodule changes first. These checkouts are edited and
published as their own repositories; the parent commit must not depend on their
uncommitted working trees.
WHY
fi

exit "$failed"
