"""Build argv for Python child processes without relying on Python on PATH."""

import os
import shutil


def command(*words):
    """Run Python words through uv, honoring an explicit UV executable override."""
    uv = os.environ.get("UV") or shutil.which("uv") or "uv"
    return [uv, "run", "--no-project", "python", *(str(word) for word in words)]
