#!/usr/bin/env bash
# Every shipped Python project keeps its own lockfile and type-check environment.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
count=0
while IFS= read -r -d '' manifest; do
  directory=$(dirname "$manifest")
  printf '== %s\n' "${directory#"$root/"}"
  uv lock --check --project "$directory"
  uv run --locked --project "$directory" \
    ty check --python "$directory/.venv" "$directory"
  count=$((count + 1))
done < <(find "$root/ship/skills" -name pyproject.toml -not -path '*/.venv/*' -print0 | sort -z)

[[ "$count" -gt 0 ]] || { echo "no Python projects under ship/skills" >&2; exit 1; }
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
printf 'PASS · python-check · %s project(s) · %s\n' "$count" "$sha"
