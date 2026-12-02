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
    # `--until <text>` ends the run the moment the grid holds it: a case that knows
    # what it is waiting for should not pay for a quiet gap as well. It is taken out
    # of the words first, so the rest are the positionals they look like.
    words = sys.argv[1:]
    until = None
    then = []
    if "--until" in words:
        at = words.index("--until")
        until = words[at + 1]
        del words[at : at + 2]
    # `--then "up6 down6"` is what the operator does next: wheel gestures, sent to the
    # console once the marker above has been seen. A scroll is only observable through
    # what the window draws afterwards, so the run keeps recording while they happen.
    if "--then" in words:
        at = words.index("--then")
        then = words[at + 1].split()
        del words[at : at + 2]
    if not words:
        print("usage: mock_ui.py <script> [cols] [rows] [--until <text>]", file=sys.stderr)
        return 2
    script = os.path.abspath(words[0])
    cols = int(words[1]) if len(words) > 1 else 100
    rows = int(words[2]) if len(words) > 2 else 30
    # Where a wheel lands: the middle of the window, which is inside a shown
    # session's events. A tuple, so nothing the loop below rebinds can change it.
    point = (max(1, cols // 2), max(1, rows // 2))
    stamp = time.strftime("%Y%m%d-%H%M%S") + "-%d" % os.getpid()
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
    marked = threading.Event()
    # Set once the window has drawn its own first frame: the cover is gone, so the
    # keys that dismissed it stop. They used to be typed for the whole run, and
    # every one of them repainted the window -- which is why a run never looked
    # quiet and every case ended on the 20-second deadline instead of on its script.
    awake = threading.Event()

    # The last complete frame, read by `clickat:` and by nothing else. A copy
    # taken by the frame loop rather than a live grid: a gesture that reads the grid
    # while it is being fed sees half of one frame and half of the next, and clicks
    # the row a name had before it moved. A box with an attribute rather than a name
    # the loop rebinds, for the reason the wheel's point states below.
    latest = {"rows": []}

    def gesture(word):
        """One gesture as the console spells it: SGR buttons 64 and 65, or a press.

        A click at a time, with a pause: the console reads one event per keystroke, and
        ten writes in one burst are not ten events.

        `clickat:<text>` presses the first row of the frame on screen that holds
        `<text>`: a case that wants to open an item knows the words it is looking at,
        never the row they happen to be drawn on.

        # Invariant

        The wheel's point comes from `point`, measured before the frame loop starts and
        never rebound: this function used to read `rows` out of this function's scope,
        and the loop below rebinds `rows` to a frame's text, so every gesture died on a
        `list // int` before a byte was written -- a wheel that never reached the
        window, and a thread that said nothing about it.
        """
        if word.startswith("clickat:"):
            wanted = word[len("clickat:") :]
            for index, row in enumerate(latest["rows"]):
                at = row.find(wanted)
                if at < 0:
                    continue
                # Columns are 1-based on the wire: a press on the mark before the
                # words a case named, which is the column an item is opened from.
                column = max(1, at)
                return [
                    ("\x1b[<0;%d;%dM" % (column, index + 1)).encode("ascii"),
                    ("\x1b[<0;%d;%dm" % (column, index + 1)).encode("ascii"),
                ]
            raise RuntimeError("%r is not on the frame" % wanted)
        direction = "up" if word.startswith("up") else "down"
        count = int(word[len(direction) :] or "1")
        button = 64 if direction == "up" else 65
        column, row = point
        return [
            ("\x1b[<%d;%d;%dM" % (button, column, row)).encode("ascii")
            for _ in range(count)
        ]

    def play():
        if not then:
            return
        marked.wait(timeout=20)
        try:
            for word in then:
                for click in gesture(word):
                    conpty.write(click)
                    time.sleep(0.08)
                time.sleep(0.4)
        except Exception as error:  # noqa: BLE001 - a console that closed ends the run
            # Said out loud: a gesture that never arrived looks exactly like a window
            # that ignored it, and the difference is the whole diagnosis.
            print("warning: the gesture %r failed: %s" % (then, error), file=sys.stderr)
            return
        time.sleep(0.8)

    # The cover is dismissed by a keystroke, not by a frame: the window says
    # "press any key" and waits, so one is sent once the console is up.
    def start():
        # The cover is dismissed by a keystroke and by nothing else, and when it is
        # ready varies with the build and the machine: a key every third of a second
        # costs nothing and cannot be too early. A stray `x` in an empty line is
        # harmless, and the run deletes its own home.
        # A resize is what makes a window repaint from scratch, so one is offered as
        # well: the cover goes on a keystroke, but a window that has not measured
        # itself yet takes neither, and a resize settles that.
        for step in range(120):
            time.sleep(0.3)
            if stop.is_set() or awake.is_set():
                return
            if step == 6:
                try:
                    conpty.resize(cols, rows)
                except Exception:  # noqa: BLE001 - a console that refuses is not fatal
                    pass
            try:
                conpty.write(b"x")
            except Exception as error:  # noqa: BLE001 - a closed console ends the run anyway
                print("warning: writing the first key: %s" % error, file=sys.stderr)
                return

    threading.Thread(target=start, daemon=True).start()
    threading.Thread(target=play, daemon=True).start()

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
    # A gesture takes seconds -- a press at a time, with a pause -- so a run that
    # gestures waits longer for quiet than one that only reads: without this, the
    # run ends between the wheel and the press it was scripted to follow.
    quiet = 6.0 if then else 2.5
    last = time.time()
    while time.time() < deadline:
        try:
            item = incoming.get(timeout=0.05)
        except queue.Empty:
            # Quiet is a fact about the *script*, never about the cover: a window
            # still showing its startup screen has drawn nothing yet, and ending the
            # run there reports "no frames" for a window that was only slow.
            if recording and frames and time.time() - last > quiet:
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
        # Named apart from `rows`, the height: a frame's text here and the pane's own
        # size above are two different things, and one used to shadow the other.
        drawn = grid.rows_text()
        # What `clickat:` reads: the frame the console finished drawing just now.
        latest["rows"] = drawn
        # The cover is not the window: nothing is recorded until the startup screen
        # has gone, or a run's frames are all "press any key".
        if not recording:
            # Neither a blank screen nor the cover is the window: the first is a paint
            # that has not happened yet, and the second says so. Recording used to
            # start on a blank one, so every case's frames were the cover.
            blank = all(not row.strip() for row in drawn)
            recording = not blank and not any("press any key" in row for row in drawn)
            if not recording:
                continue
            awake.set()
        frames.append((when, drawn))
        if until and any(until in row for row in drawn):
            if not then:
                break
            if not marked.is_set():
                marked.set()
                # Keep recording while the gestures play out; the check reads those.
                last = time.time() + 2.6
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
