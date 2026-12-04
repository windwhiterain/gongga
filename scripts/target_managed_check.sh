#!/usr/bin/env bash
# Fails when a checkout of this repository keeps a `target` directory that mbx does not
# manage: only a link into mbx's managed root is collected by `mbx gc`, so a plain
# directory is disk nothing reclaims. See `AGENTS.md`, "mbx 缓存".
#
# Prints one row per checkout and exits 1 when any is unmanaged, 0 when all are,
# 2 when the repository cannot be read.
set -u

root=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel 2>/dev/null) || {
    echo "not a git checkout" >&2
    exit 2
}

status=0
while read -r path; do
    target="$path/target"
    if [ ! -e "$target" ] && [ ! -L "$target" ]; then
        continue
    fi
    if [ -L "$target" ]; then
        echo "managed    $path"
        continue
    fi
    link=$(powershell -NoProfile -Command \
        "(Get-Item -LiteralPath '$target' -ErrorAction SilentlyContinue).LinkType" 2>/dev/null | tr -d '\r\n')
    if [ -n "$link" ]; then
        echo "managed    $path ($link)"
    else
        echo "UNMANAGED  $path"
        status=1
    fi
done < <(git -C "$root" worktree list --porcelain | awk '/^worktree /{print $2}')

exit "$status"