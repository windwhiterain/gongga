"""Watch for windows appearing, from a process that has no console of its own.

`pythonw.exe` has no console, so a `PseudoConsoleWindow` belonging to a terminal that
launched this watcher is not part of the answer.

Three things this watcher gets right and its predecessors did not:

* A window handle is not an identity: a handle freed by a closing window is handed to
  the next one, so a report keyed on `hwnd` calls a brand-new window "already seen".
  The key is the handle, the pid, the title, and when that pid started.
* A window's owner is not a window's maker, so a hit names the owning process and the
  chain of parents that started it.
* Process facts are read once per round, not once per window: a `powershell` call per
  window is slower than the windows themselves.
"""

import ctypes
import ctypes.wintypes as wintypes
import os
import subprocess
import sys
import time

user32 = ctypes.WinDLL("user32", use_last_error=True)

WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
user32.EnumWindows.argtypes = [WNDENUMPROC, wintypes.LPARAM]
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]

CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)

# One pipe-separated row per process: pid, parent, name, start time, image path.
PROCESS_SCRIPT = (
    "Get-CimInstance Win32_Process | ForEach-Object { "
    "'{0}|{1}|{2}|{3}|{4}' -f $_.ProcessId, $_.ParentProcessId, $_.Name, $_.CreationDate, $_.ExecutablePath }"
)


def processes():
    """Every process's pid, parent, name, start time and image, in one call."""
    try:
        out = subprocess.run(
            ["powershell", "-NoProfile", "-NonInteractive", "-Command", PROCESS_SCRIPT],
            capture_output=True,
            text=True,
            timeout=60,
            creationflags=CREATE_NO_WINDOW,
        )
        table = {}
        for line in out.stdout.splitlines():
            fields = line.split("|", 4)
            if len(fields) < 5 or not fields[0].strip().isdigit():
                continue
            pid = int(fields[0])
            table[pid] = {
                "parent": int(fields[1]) if fields[1].strip().isdigit() else 0,
                "name": fields[2].strip(),
                "started": fields[3].strip(),
                "image": fields[4].strip(),
            }
        return table
    except Exception as error:  # a diagnosis that fails must not end the watch
        return {"error": str(error)}


def top_level_windows():
    found = []

    def each(hwnd, _):
        name = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, name, 256)
        title = ctypes.create_unicode_buffer(512)
        user32.GetWindowTextW(hwnd, title, 512)
        pid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        found.append(
            {
                "hwnd": hwnd,
                "shown": bool(user32.IsWindowVisible(hwnd)),
                "pid": pid.value,
                "class": name.value,
                "title": title.value,
            }
        )
        return True

    user32.EnumWindows(WNDENUMPROC(each), 0)
    return found


def chain(table, pid):
    """`image(pid) <- parent(name) <- ...`, out of the table this round already read."""
    parts = []
    at = pid
    for _ in range(5):
        row = table.get(at)
        if not row:
            parts.append("gone(%s)" % at)
            break
        parts.append("%s(%s)[%s]" % (row["name"], at, row["image"]))
        at = row["parent"]
        if not at:
            break
    return " <- ".join(parts)


def main(argv):
    seconds = int(argv[1]) if len(argv) > 1 else 600
    here = os.path.dirname(os.path.abspath(__file__))
    out_path = argv[2] if len(argv) > 2 else os.path.join(here, "watch.txt")

    table = processes()
    seen = set()
    for window in top_level_windows():
        row = table.get(window["pid"], {})
        seen.add((window["hwnd"], window["pid"], window["title"], row.get("started")))

    with open(out_path, "w", encoding="utf-8") as log:
        log.write(
            "watching from %s for %ds; %d windows open, %d processes read\n"
            % (time.strftime("%H:%M:%S"), seconds, len(seen), len(table))
        )
        log.flush()
        end = time.time() + seconds
        while time.time() < end:
            windows = top_level_windows()
            fresh = []
            for window in windows:
                row = table.get(window["pid"], {})
                key = (window["hwnd"], window["pid"], window["title"], row.get("started"))
                if key not in seen:
                    fresh.append((key, window))
            if fresh:
                # Only a round with news pays for the process table.
                table = processes()
                for key, window in fresh:
                    row = table.get(window["pid"], {})
                    seen.add((window["hwnd"], window["pid"], window["title"], row.get("started")))
                    log.write(
                        "%s %s class=%s owner=%s title=%r\n    %s\n"
                        % (
                            time.strftime("%H:%M:%S"),
                            "VISIBLE" if window["shown"] else "hidden",
                            window["class"],
                            window["pid"],
                            window["title"],
                            chain(table, window["pid"]),
                        )
                    )
                log.flush()
            time.sleep(0.05)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))