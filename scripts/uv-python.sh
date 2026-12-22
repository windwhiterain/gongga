#!/usr/bin/env bash
# Run Python only through uv; scripts without their own project need no environment.
set -euo pipefail

exec uv run --no-project python "$@"
