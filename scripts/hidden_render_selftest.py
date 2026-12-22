#!/usr/bin/env -S uv run --no-project python
"""Verify hidden sessions stay in the client copy without crossing the render pipe."""

import importlib.util
import json
import os
from pathlib import Path
import queue
import subprocess
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("tui_live", ROOT / "scripts/tui_live.py")
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


def command(home, port, name, args):
    cli = home / "bin/gongga-cli.cmd"
    prefix = ["cmd", "/c", str(cli)] if cli.exists() else [str(home / "bin/gongga-cli")]
    payload = json.dumps({"name": name, "args": args})
    result = subprocess.run(
        prefix + ["--home", str(home), "--server", f"127.0.0.1:{port}", payload],
        capture_output=True, text=True, timeout=30,
    )
    if result.returncode:
        raise RuntimeError(f"{name} failed: {result.stdout}{result.stderr}")
    return result.stdout


def main():
    run = ROOT / ".dev/hidden-render-selftest"
    if run.exists():
        live.wipe(str(run))
    run.mkdir(parents=True)
    home = run / "home"
    home.mkdir()
    common = subprocess.run(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.strip()
    subprocess.run(
        ["git", "clone", "-q", str(Path(common).parent / "ship"), str(home / "ship")],
        check=True,
    )
    options = live.build_parser().parse_args([
        "--fake", "plain", "--tool", "", "--home", str(home),
        "--client-home", str(run / "client"),
    ])
    os.environ["FAKE_LLM_SLOW_REASONING"] = "hidden-stream-token"
    os.environ["FAKE_LLM_SLOW_PIECES"] = "hidden-answer-token"
    os.environ["FAKE_LLM_SLOW_PAUSE"] = "5"
    stack = live.Stack(options, str(run), lambda stage: print(stage, flush=True))
    client = None
    started = time.monotonic()
    try:
        stack.start_fake()
        port = stack.start_server(stack.fake_port)
        config = {"model_config": {"model": "fake/stream-model"}}
        command(home, port, "set_session", {"id": "main", "config": config})
        hidden_names = [f"hidden-{index:02}" for index in range(12)]
        for name in hidden_names:
            command(home, port, "set_session", {"id": name, "config": config})
        for name in hidden_names:
            command(home, port, "send_message", {"session": name, "message": "hidden stream"})
        command(home, port, "send_message", {"session": "main", "message": "main stream"})

        client_exe = ROOT / "target/debug/gongga-client.exe"
        client = subprocess.Popen(
            [str(client_exe), "--client_only", "--home", str(home),
             "--client-home", options.client_home, "--server", f"127.0.0.1:{port}"],
            cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=(run / "client.log").open("w"), text=True, bufsize=1,
        )
        frames = queue.Queue()
        def read():
            for line in client.stdout:
                try:
                    frames.put(json.loads(line))
                except ValueError:
                    pass
        threading.Thread(target=read, daemon=True).start()

        def send(intent):
            client.stdin.write(json.dumps(intent) + "\n")
            client.stdin.flush()

        def geometry(name):
            send({"intent": "room", "windows": [[name, 20]]})
            send({"intent": "columns", "windows": [[name, 100]]})
            send({"intent": "viewport", "windows": [[name, 0, 19, True]]})

        send({"intent": "operate", "operation": {
            "op": "render_session", "session": "main", "show": True, "solo": True,
        }})
        geometry("main")
        deadline = time.time() + 2
        hidden_before = 0
        while time.time() < deadline:
            try:
                frame = frames.get(timeout=0.1)
            except queue.Empty:
                continue
            hidden_before += frame.get("window") in hidden_names
        if hidden_before:
            raise SystemExit(f"FAIL · {hidden_before} hidden frame(s) crossed before show")

        shown_hidden = hidden_names[0]
        send({"intent": "operate", "operation": {
            "op": "render_session", "session": shown_hidden, "show": True, "solo": True,
        }})
        geometry(shown_hidden)
        deadline = time.time() + 5
        hidden_after = 0
        hidden_replace_rows = 0
        while time.time() < deadline:
            try:
                frame = frames.get(timeout=0.1)
            except queue.Empty:
                continue
            hidden_after += frame.get("window") == shown_hidden
            if frame.get("type") == "replace" and frame.get("window") == shown_hidden:
                hidden_replace_rows += len(frame.get("rows") or [])
        if not hidden_after or not hidden_replace_rows:
            raise SystemExit(
                f"FAIL · frames={hidden_after} but replacement rows={hidden_replace_rows}"
            )
        sha = subprocess.run(
            ["git", "describe", "--always", "--dirty"], cwd=ROOT,
            capture_output=True, text=True, check=True,
        ).stdout.strip()
        print(
            f"PASS · {time.monotonic() - started:.2f}s · {sha} · "
            f"hidden-before={hidden_before} · hidden-after={hidden_after} · "
            f"replace-rows={hidden_replace_rows}"
        )
    finally:
        if client is not None:
            client.stdin.close()
            client.wait(timeout=10)
        stack.stop()
        live.wipe(str(run))


if __name__ == "__main__":
    main()
