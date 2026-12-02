#!/usr/bin/env python3
"""Drive a window from a scripted stream of frames, with no server behind it.

The window is the real `gongga-tui.exe`, in a pseudo-console, as in
`tui_live.py`. What it talks to is `gongga-mock-client.exe` -- a stand-in that
writes the frames a script holds and drops the intents it reads -- placed beside
the window under the name the window looks for. So there is no endpoint, no
server home, no content clone, no model and no sleeping on a turn: a frame is on
the grid a few milliseconds after the script hands it over.

    python scripts/mock_ui.py <script> [cols] [rows]

The script is `gongga-mock-client`'s: one frame per line, in the wire's own
words, with `#wait <ms>` between them where a pause is wanted.
"""

import os
import queue
import shutil
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import tui_live as live  # noqa: E402


def main():
    if len(sys.argv) < 2:
        print(__doc__.strip().splitlines()[0], file=sys.stderr)
        print("usage: mock_ui.py <script> [cols] [rows]", file=sys.stderr)
        return 2
    script = os.path.abspath(sys.argv[1])
    cols = int(sys.argv[2]) if len(sys.argv) > 2 else 100
    rows = int(sys.argv[3]) if len(sys.argv) > 3 else 30
    stamp = time.strftime("%Y%m%d-%H%M%S")
    run_dir = os.path.join(live.DEV, "mock", stamp)
    bin_dir = os.path.join(run_dir, "bin")
    os.makedirs(bin_dir)
    # The window starts `gongga-client` from beside itself: the stand-in is that
    # name, so the window's own spawn finds it and nothing else changes.
    tui = os.path.join(bin_dir, "gongga-tui.exe")
    shutil.copy(os.path.join(live.ROOT, "target", "debug", "gongga-tui.exe"), tui)
    shutil.copy(
        os.path.join(live.ROOT, "target", "debug", "gongga-mock-client.exe"),
        os.path.join(bin_dir, "gongga-client.exe"),
    )
    bridge = os.path.join(run_dir, "pty_bridge.py")
    live.write_bridge(bridge)
    environment = live._child_environment({"GONGGA_MOCK_SCRIPT": script})
    conpty = live.ConPty(
        cols, rows, bridge, sys.executable, os.path.join(run_dir, "client.status")
    )
    # Its own client home, inside the run directory: nothing of this run may land in
    # the operator's home.
    conpty.spawn(
        tui,
        ["--home", run_dir, "--client-home", os.path.join(run_dir, "client")],
        live.ROOT,
        environment,
    )

    incoming = queue.Queue()
    stop = threading.Event()

    def reader():
        while not stop.is_set():
            try:
                when, data = conpty.read()
            except live.EndOfStream:
                break
            except live.ConPtyError:
                break
            incoming.put((when, data))
        incoming.put(None)

    threading.Thread(target=reader, daemon=True).start()
    grid = live.Terminal(cols, rows)
    frames = []
    # A script is over when the window has been quiet for a while: the stand-in
    # closes its stdout, the window sees the client leave, and the console ends.
    deadline = time.time() + 30
    quiet = 0.6
    last = time.time()
    while time.time() < deadline:
        try:
            item = incoming.get(timeout=0.05)
        except queue.Empty:
            if frames and time.time() - last > quiet:
                break
            continue
        if item is None:
            break
        when, data = item
        last = time.time()
        grid.feed(live.decode_text(data.decode("utf-8", "replace")))
        frames.append((when, grid.rows_text()))
    stop.set()
    try:
        conpty.close()
    except Exception as error:  # noqa: BLE001 - a closed console is not a failure
        print("warning: closing the pseudo-console: %s" % error, file=sys.stderr)
    out = os.path.join(run_dir, "frames.txt")
    with open(out, "w", encoding="utf-8", newline="\n") as handle:
        for index, (when, rows_text) in enumerate(frames, start=1):
            handle.write("=== frame %d  t=+%dms\n" % (index, int(when * 1000)))
            for row in rows_text:
                handle.write(row.rstrip() + "\n")
            handle.write("\n")
    print("frames: %d" % len(frames))
    print("run directory: %s" % run_dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
