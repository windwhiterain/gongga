"""Drive a real `gongga-client` child through a turn whose inbox gets a message.

The fake LLM streams its answer slowly, so the second `send_message` lands while the
final step is still streaming. What the run has to show: the finished turn is counted
(its `turn_end` record with its answer row), the message gets a turn of its own right
after it, and the client raises one notice -- for the stop that ends the run, never for
the round the server continues.

The client's stdin is a pipe this process holds open: an empty file is an immediate EOF
(which ends the client) and a name pipe is not usable here. `GONGGA_NOTICE_DUMP` makes
the client write each toast it raises to a file, so a verification pops nothing on the
operator's desktop.
"""

import json
import os
import queue
import sqlite3
import subprocess
import sys
import threading
import time

root, work, home, client_home, addr, key, client_bin = sys.argv[1:8]

fails = 0
session = "inbox/turn"


def ok(name, passed, detail=""):
    global fails
    if not passed:
        fails += 1
    print("  %s %s%s" % ("ok  " if passed else "FAIL", name, ("  " + detail) if detail else ""))


def notices():
    path = os.path.join(work, "inboxturn-dump.jsonl")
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


def count(name):
    return sum(1 for row in notices() if row.get("title") == name)


def wait(pred, timeout):
    end = time.time() + timeout
    while time.time() < end:
        if pred():
            return True
        time.sleep(0.2)
    return False


def cli(payload):
    # `gongga-cli` speaks the HTTP endpoint; the client child speaks UDP, which is `addr`.
    with open(os.path.join(home, "server.http"), encoding="utf-8") as f:
        http = f.read().strip()
    done = subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", http, "--key", key, json.dumps(payload)],
        capture_output=True, text=True,
    )
    return done.stdout


def query(sql, args=()):
    conn = sqlite3.connect("file:%s/gongga.db?mode=ro" % home, uri=True)
    try:
        return conn.execute(sql, args).fetchall()
    except sqlite3.Error:
        return []
    finally:
        conn.close()


def session_id():
    rows = query("select id from sessions where name = ?", (session,))
    return rows[0][0] if rows else None


def events(kind):
    sid = session_id()
    if sid is None:
        return []
    return query(
        "select payload, created_at from events where session_id = ? and kind = ? order by id",
        (sid, kind),
    )


def streaming():
    # A draft row is written as the answer streams, and settled when the step lands:
    # its presence is the instant the final step is still being answered.
    sid = session_id()
    if sid is None:
        return False
    return bool(query("select 1 from drafts where session_id = ? limit 1", (sid,)))


def turns():
    return [json.loads(payload) for payload, _ in events("turn_end")]


def step_turns():
    sid = session_id()
    if sid is None:
        return []
    rows = query("select distinct turn from steps where session_id = ? order by turn", (sid,))
    return [row[0] for row in rows]


env = dict(os.environ, GONGGA_NOTICE_DUMP=os.path.join(work, "inboxturn-dump.jsonl"),
           GONGGA_KEY=key)
child = subprocess.Popen(
    [client_bin, "--client_only", "--home", home, "--client-home", client_home,
     "--server", addr, "--key", key, "--parent", "990010"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    stderr=open(os.path.join(work, "inboxturn-client.err"), "wb"), env=env)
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

    cli({"name": "set_session",
         "args": {"id": session, "config": {"model_config": {"model": "fake/inbox-flash"}}}})
    cli({"name": "send_message", "args": {"session": session, "message": "first question"}})
    ok("(a) the first answer is streaming", wait(streaming, 60))
    answer = cli({"name": "send_message",
                  "args": {"session": session, "message": "second question"}})
    ok("(b) the second message was queued into the inbox", "message queued" in answer, answer)

    ok("(c) the answer turn ended", wait(lambda: len(turns()) >= 1, 60))
    time.sleep(0.6)
    ok("(d) the continued round raised no notice (%d)" % count(session), count(session) == 0)
    ok("(e) the message's own turn ended too", wait(lambda: len(turns()) >= 2, 60))

    ended = turns()
    ok("(f) both turns were counted (%d)" % len(ended), len(ended) == 2)
    ok("(g) each ended with an answer",
       all("answer_index" in turn for turn in ended[:2]))
    ok("(h) and they are turns 1 and 2 (%s)" % [turn.get("turn") for turn in ended[:2]],
       [turn.get("turn") for turn in ended[:2]] == [1, 2])
    indices = [turn.get("answer_index") for turn in ended[:2]]
    ok("(i) with different answer rows (%s)" % indices,
       len(set(indices)) == 2 and None not in indices)
    ok("(j) steps ran under both turns (%s)" % step_turns(), step_turns() == [1, 2])

    delivered = query(
        "select [index], created_at from messages where session_id = ? and kind = 'inject'"
        " and display like '%second question%'", (session_id(),))
    ok("(k) the message is a row of its own", len(delivered) == 1)
    if delivered and ended:
        ok("(l) written after the turn it arrived during had ended",
           delivered[0][1] >= events("turn_end")[0][1])
    left = query("select count(*) from pending_tasks where session = ?", (session,))
    ok("(m) no pending row was left (%s)" % left, left and left[0][0] == 0)

    ok("(n) the stop at the end raised one notice", wait(lambda: count(session) >= 1, 60))
    time.sleep(1.0)
    ok("(o) and only one (%d)" % count(session), count(session) == 1)
    ok("(p) saying the turn ended",
       any(row.get("body") == "the turn ended" for row in notices()
           if row.get("title") == session))
finally:
    child.terminate()
    try:
        child.wait(timeout=10)
    except subprocess.TimeoutExpired:
        child.kill()

sys.exit(1 if fails else 0)
