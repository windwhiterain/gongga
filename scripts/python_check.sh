#!/usr/bin/env bash
# Every shipped Python project and the community root keep their own lockfile and type-check environment.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
community_root=${GONGGA_AGENTS_PATH:-$root/gongga-agents}
[[ -f "$community_root/pyproject.toml" ]] || { echo "no community pyproject.toml under $community_root" >&2; exit 1; }
community_root=$(cd "$community_root" && pwd)
count=0
while IFS= read -r -d '' manifest; do
  directory=$(dirname "$manifest")
  printf '== %s\n' "${directory#"$root/"}"
  uv lock --check --project "$directory"
  uv run --locked --project "$directory" \
    ty check --python "$directory/.venv" "$directory"
  count=$((count + 1))
done < <(
  find "$root/ship/skills" -name pyproject.toml -not -path '*/.venv/*' -print0 | sort -z
  printf '%s\0' "$community_root/pyproject.toml"
)

[[ "$count" -gt 0 ]] || { echo "no Python projects found" >&2; exit 1; }
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
printf 'PASS · python-check · %s project(s) · %s\n' "$count" "$sha"