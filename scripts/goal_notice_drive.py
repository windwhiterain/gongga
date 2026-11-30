"""Drive a real `gongga-client` child, with no front-end, and read its notices.

The client's stdin is a pipe this process holds open: an empty file is an immediate EOF
(which ends the client) and a name pipe is not usable here. `GONGGA_NOTICE_DUMP` makes
the client write each toast it raises to a file, so a verification pops nothing on the
operator's desktop.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time

root, work, home, client_home, addr, key, client_bin = sys.argv[1:8]

fails = 0


def ok(name, passed, detail=""):
    global fails
    if not passed:
        fails += 1
    print("  %s %s%s" % ("ok  " if passed else "FAIL", name, ("  " + detail) if detail else ""))


def notices():
    path = os.path.join(work, "goalnotice-dump.jsonl")
    try:
        text = open(path, encoding="utf-8").read()
    except OSError:
        return []
    out = []
    for line in text.splitlines():
        try:
            out.append(json.loads(line))
        except ValueError:
            continue
    return out


def count(session):
    return sum(1 for row in notices() if row.get("title") == session)


def wait(pred, timeout):
    end = time.time() + timeout
    while time.time() < end:
        if pred():
            return True
        time.sleep(0.2)
    return False


def cli(payload):
    subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", addr, "--key", key, json.dumps(payload)],
        capture_output=True,
    )


def goal_turns(name):
    import sqlite3

    c = sqlite3.connect("file:%s/gongga.db?mode=ro" % home, uri=True)
    try:
        row = c.execute(
            "select count(*) from events where kind='goal_turn' and session_id="
            "(select id from sessions where name = ?)", (name,)).fetchone()
        return row[0] if row else 0
    except sqlite3.Error:
        return 0
    finally:
        c.close()


env = dict(os.environ, GONGGA_NOTICE_DUMP=os.path.join(work, "goalnotice-dump.jsonl"),
           GONGGA_KEY=key)
child = subprocess.Popen(
    [client_bin, "--client_only", "--home", home, "--client-home", client_home,
     "--server", addr, "--key", key, "--parent", "990009"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    stderr=open(os.path.join(work, "goalnotice-client.err"), "wb"), env=env)
greeted = threading.Event()
frames = queue.Queue()


def read():
    for raw in child.stdout:
        line = raw.decode("utf-8", "replace").rstrip("\r\n")
        if not line:
            continue
        frames.put(line)
        try:
            if json.loads(line).get("type") == "server":
                greeted.set()
        except ValueError:
            pass
    frames.put(None)


threading.Thread(target=read, daemon=True).start()

try:
    if not greeted.wait(60):
        print("FAIL the client never greeted the server")
        sys.exit(1)

    # (0) the same client does raise one for a session holding no goal.
    cli({"name": "set_session", "args": {"id": "plain", "model": "fake/goal-flash"}})
    cli({"name": "send_message", "args": {"session": "plain", "message": "work"}})
    ok("(0) a session with no goal raises the notice", wait(lambda: count("plain") >= 1, 60))

    # (a) rounds the server continues raise nothing.
    cli({"name": "set_session", "args": {"id": "goal/a", "model": "fake/goal-flash"}})
    cli({"name": "set_goal", "args": {"session": "goal/a",
                                     "prompt": "count to ten, one number per turn"}})
    many = wait(lambda: goal_turns("goal/a") >= 3, 60)
    ok("(a) the goal ran several rounds (%d)" % goal_turns("goal/a"), many)
    time.sleep(3)
    ok("(a) not one of them raised a notice (%d)" % count("goal/a"), count("goal/a") == 0)

    # (b) the round that pauses the goal does.
    cli({"name": "set_goal", "args": {"session": "goal/a", "paused": True}})
    ok("(b) the round that paused it raised one", wait(lambda: count("goal/a") >= 1, 60))
    ok("(b) and it says the turn ended",
       any(r.get("body") == "the turn ended" for r in notices() if r.get("title") == "goal/a"))

    # (c) a failure is a round that ends the chain, so it raises one too.
    cli({"name": "set_session", "args": {"id": "goal/b", "model": "broken/goal-broken"}})
    cli({"name": "set_goal", "args": {"session": "goal/b", "prompt": "do the work"}})
    ok("(c) a failed goal turn raised a notice", wait(lambda: count("goal/b") >= 1, 60))
    ok("(c) and it says the turn failed",
       any(r.get("body") == "the turn failed" for r in notices() if r.get("title") == "goal/b"))
finally:
    child.terminate()
    try:
        child.wait(timeout=10)
    except subprocess.TimeoutExpired:
        child.kill()

sys.exit(1 if fails else 0)