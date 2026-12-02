"""Reproduce the case the operator reported: a monitor session's turn end, and no notice.

Drives a real `gongga-client` child (no front-end) with `GONGGA_NOTICE_DUMP` set, then
makes `@monitor/providers` take a turn -- a session's failed turn is what hands it one --
and prints every `Status` frame the client got plus every notice it raised.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time

root, work, home, client_home, addr, key, client_bin = sys.argv[1:8]

env = dict(os.environ, GONGGA_NOTICE_DUMP=os.path.join(work, "mongo-dump.jsonl"),
           GONGGA_KEY=key)
dump = os.path.join(work, "mongo-dump.jsonl")
open(dump, "w").close()

child = subprocess.Popen(
    [client_bin, "--client_only", "--home", home, "--client-home", client_home,
     "--server", addr, "--key", key, "--parent", "990009"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    stderr=open(os.path.join(work, "mongo-client.err"), "wb"), env=env)
frames = queue.Queue()


def read():
    for raw in child.stdout:
        line = raw.decode("utf-8", "replace").rstrip("\r\n")
        if line:
            frames.append if False else frames.put(line)
    frames.put(None)


threading.Thread(target=read, daemon=True).start()


def cli(payload):
    return subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", addr, "--key", key, json.dumps(payload)],
        capture_output=True, text=True)


seen = []


def drain(seconds):
    end = time.time() + seconds
    while time.time() < end:
        try:
            line = frames.get(timeout=0.3)
        except queue.Empty:
            continue
        if line is None:
            return
        try:
            frame = json.loads(line)
        except ValueError:
            continue
        seen.append(frame)


def statuses(session):
    return [f for f in seen
            if f.get("type") == "status" or
            (f.get("type") in ("session", "sessions") and session in json.dumps(f))]


def notices():
    try:
        text = open(dump, encoding="utf-8").read()
    except OSError:
        return []
    out = []
    for line in text.splitlines():
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


try:
    drain(8)
    print("greeted:", any(f.get("type") == "server" for f in seen))

    # A session that will fail, so the monitor is handed a report.
    print("== fail a session ==")
    r = cli({"name": "set_session",
             "args": {"id": "broken/one", "config": {"model_config": {"model": "broken/goal-broken"}}}})
    print("set_session rc=", r.returncode, "out=", r.stdout.strip()[-800:], "err=", r.stderr.strip()[-400:])
    r = cli({"name": "send_message", "args": {"session": "broken/one", "message": "hi"}})
    print("send_message rc=", r.returncode, "out=", r.stdout.strip()[-800:], "err=", r.stderr.strip()[-400:])

    # Wait for the monitor session to appear, run its turn, and end.
    for _ in range(60):
        drain(1)
        names = [f for f in seen if f.get("type") == "session"]
        if any(f.get("session", {}).get("name") == "@monitor/providers" for f in names):
            break

    print("== monitor frames ==")
    for f in seen:
        text = json.dumps(f)
        if "@monitor/providers" in text:
            print(text[:300])

    print("== every status frame ==")
    for f in seen:
        if f.get("type") == "status":
            print(json.dumps(f))

    print("== notices ==", notices())
finally:
    child.terminate()
    try:
        child.wait(timeout=10)
    except subprocess.TimeoutExpired:
        child.kill()