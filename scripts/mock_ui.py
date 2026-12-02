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
    environment = live._child_environment(
        {
            "GONGGA_MOCK_SCRIPT": script,
            # The window reads this from its own environment and its stand-in
            # inherits it; a flag here would be read as the *client's* word and the
            # window would never start at all.
            "GONGGA_CLIENT_HOME": os.path.join(run_dir, "client"),
        }
    )
    conpty = live.ConPty(
        cols, rows, bridge, sys.executable, os.path.join(run_dir, "client.status")
    )
    # The window is started the way the live harness starts it: a window that does
    # not start a server of its own, with a home of this run's own.
    conpty.spawn(
        tui,
        ["--client_only", "--home", os.path.join(run_dir, "home")],
        live.ROOT,
        environment,
    )

    incoming = queue.Queue()
    stop = threading.Event()

    # The cover is dismissed by a keystroke, not by a frame: the window says
    # "press any key" and waits, so one is sent once the console is up.
    def start():
        # The cover is dismissed by a keystroke and by nothing else, and when it is
        # ready varies with the build and the machine: a key every third of a second
        # costs nothing and cannot be too early. A stray `x` in an empty line is
        # harmless, and the run deletes its own home.
        for _ in range(120):
            time.sleep(0.3)
            if stop.is_set():
                return
            try:
                conpty.write(b"x")
            except Exception as error:  # noqa: BLE001 - a closed console ends the run anyway
                print("warning: writing the first key: %s" % error, file=sys.stderr)
                return

    threading.Thread(target=start, daemon=True).start()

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
    raw = []
    recording = False
    # A script is over when the window has been quiet for a while: the stand-in
    # closes its stdout, the window sees the client leave, and the console ends.
    deadline = time.time() + 20
    quiet = 2.5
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
        text = data.decode("utf-8", "replace")
        raw.append(text)
        grid.feed(live.decode_text(text))
        # A real terminal answers what the window asks it at startup, and the window
        # waits for those answers before it draws anything past the cover. The bridge
        # is a dumb pipe, so the answers are given here.
        for asked, answer in (
            ("\x1b[16t", "\x1b[6;16;8t"),
            ("\x1b[5n", "\x1b[0n"),
            ("\x1b[c", "\x1b[?1;2c"),
            ("\x1b_Gi=31", "\x1b_Gi=31;OK\x1b\\"),
        ):
            if asked in text:
                try:
                    conpty.write(answer.encode("ascii"))
                except Exception:  # noqa: BLE001 - a closed console ends the run anyway
                    pass
        rows = grid.rows_text()
        # The cover is not the window: nothing is recorded until the startup screen
        # has gone, or a run's frames are all "press any key".
        if not recording:
            recording = not any("press any key" in row for row in rows)
            if not recording:
                continue
        frames.append((when, rows))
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
    with open(os.path.join(run_dir, "raw.txt"), "w", encoding="utf-8") as handle:
        handle.write("".join(raw))
    print("frames: %d" % len(frames))
    print("run directory: %s" % run_dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
