#!/usr/bin/env bash
# Selective client/UI evolution on real processes and a real pseudo-console.
#
# One temporary home, one TUI lifecycle: client-only keeps the TUI and server
# pids; UI-only replaces the window and restarts the server binary it already
# owned, once with the cover visible and once with it dismissed; then an
# outer-supervisor owner with a receipt, a failed client handoff that keeps the
# old client, and a follow-up handoff after it. One verdict line at the end.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin=${GONGGA_EVOLVE_SELFTEST_BIN:-"$root/target/debug"}
work="$root/.dev/selftest/client-ui-evolve-$$"
mkdir -p "$work"

server_bin="$bin/gongga-server"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
client_bin="$bin/gongga-client"; [[ -x "$client_bin" ]] || client_bin="$bin/gongga-client.exe"
tui_bin="$bin/gongga-tui"; [[ -x "$tui_bin" ]] || tui_bin="$bin/gongga-tui.exe"
relay_bin="$bin/gongga-relay"; [[ -x "$relay_bin" ]] || relay_bin="$bin/gongga-relay.exe"
for program in "$server_bin" "$client_bin" "$tui_bin" "$relay_bin"; do
  [[ -x "$program" ]] || { echo "build first: cargo build" >&2; exit 1; }
done

root=$(cygpath -m "$root")
work=$(cygpath -m "$work")
server_bin=$(cygpath -m "$server_bin")
client_bin=$(cygpath -m "$client_bin")
tui_bin=$(cygpath -m "$tui_bin")
relay_bin=$(cygpath -m "$relay_bin")

uv run --no-project python - "$root" "$work" "$server_bin" "$client_bin" "$tui_bin" "$relay_bin" <<'PY'
import json
import os
import queue
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import traceback

root, work, server_bin, client_bin, tui_bin, relay_bin = sys.argv[1:7]
scripts = os.path.join(root, "scripts")
sys.path.insert(0, scripts)
import tui_live

home = os.path.join(work, "home")
client_home = os.path.join(work, "client-home")
os.makedirs(home, exist_ok=True)
os.makedirs(client_home, exist_ok=True)

# A worktree's submodule directories are empty until initialized. The main
# checkout already has the content, so seed from it without a network fetch.
if not os.path.isdir(os.path.join(root, "ship")) or not os.listdir(os.path.join(root, "ship")):
    common = subprocess.check_output(
        ["git", "-C", root, "rev-parse", "--path-format=absolute", "--git-common-dir"],
        text=True,
    ).strip()
    tui_live.ROOT = os.path.dirname(common)
seed = tui_live.seed_ship_checkout(home)
if seed.startswith("cannot") or seed.startswith("no local"):
    raise RuntimeError("cannot seed the temporary home's ship checkout: " + seed)

port = tui_live.free_port("udp")
addr = "127.0.0.1:%d" % port
key = "client-ui-evolve-selftest-key"
roster = os.path.join(work, "roster.toml")
with open(roster, "w", encoding="utf-8") as handle:
    handle.write(
        '''[[provider]]
id = "fake"
name = "Fake"
key_env = "CLIENT_UI_EVOLVE_SELFTEST_KEY"
cache_ttl_tiers = { "5m" = 300, "1h" = 3600 }

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
'''
    )

environment = tui_live._child_environment(
    {
        "GONGGA_HOME": home,
        "GONGGA_CLIENT_HOME": client_home,
        "GONGGA_PROVIDERS_CATALOG": roster,
        "GONGGA_MODEL": "fake/flash-fake",
        "CLIENT_UI_EVOLVE_SELFTEST_KEY": "sk-fake",
        "GONGGA_NOTICE_DUMP": os.path.join(work, "notices.jsonl"),
        "GONGGA_TUI_DEBUG_KEYS": os.path.join(work, "keys.log"),
    }
)

checks = []


def ok(name, passed, detail=""):
    checks.append(bool(passed))
    print(("  ok   " if passed else "  FAIL ") + name + ((" -- " + detail) if detail and not passed else ""))


def alive(pid):
    if not pid:
        return False
    result = subprocess.run(
        ["tasklist", "/FI", "PID eq %s" % pid, "/NH"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return str(pid) in result.stdout


def read_pid(path):
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return handle.read().strip()
    except OSError:
        return ""


def wait_pid(path, timeout=20.0, different=None):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        pid = read_pid(path)
        if pid.isdigit() and pid != different and alive(pid):
            return pid
        time.sleep(0.1)
    return ""


def read_receipt(path, timeout=20.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            with open(path, "r", encoding="utf-8") as handle:
                value = json.load(handle)
            if isinstance(value, dict) and isinstance(value.get("ok"), bool):
                return value
        except (OSError, ValueError):
            pass
        time.sleep(0.1)
    return {}


def powershell(command):
    result = subprocess.run(
        ["powershell", "-NoProfile", "-Command", command],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return result.stdout.strip()


def child_pid(parent, name):
    said = powershell(
        "(Get-CimInstance Win32_Process -Filter \"Name='%s'\") | "
        "Where-Object { $_.ParentProcessId -eq %s } | "
        "ForEach-Object { $_.ProcessId }" % (name, int(parent))
    )
    for word in said.split():
        if word.isdigit() and alive(word):
            return word
    return ""


def command_line(pid):
    return powershell(
        "(Get-CimInstance Win32_Process -Filter 'ProcessId=%s').CommandLine" % int(pid)
    )


def wait_child(parent, name, timeout=20.0, different=None):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        pid = child_pid(parent, name)
        if pid and pid != different:
            return pid
        time.sleep(0.1)
    return ""


def cli(payload):
    return subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", read_pid(os.path.join(home, "server.http")),
         "--key", key, json.dumps(payload)],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=20,
    )


def wait_cli(timeout=20.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if os.path.exists(os.path.join(home, "bin", "gongga-cli")) and read_pid(os.path.join(home, "server.http")):
            answer = cli({"name": "ls_session", "args": {"path": "/"}})
            if answer.returncode == 0:
                return True
        time.sleep(0.1)
    return False


conpty = None
reader = None
reader_stop = threading.Event()
output = bytearray()
output_lock = threading.Lock()
recorded = []
try:
    bridge = os.path.join(work, "pty_bridge.py")
    status = os.path.join(work, "tui.status")
    tui_live.write_bridge(bridge)
    conpty = tui_live.ConPty(100, 30, bridge, [sys.executable], status)

    def drain():
        while not reader_stop.is_set():
            try:
                _, data = conpty.read()
                with output_lock:
                    output.extend(data)
            except tui_live.EndOfStream:
                return
            except Exception:
                return

    def wait_output(needle, timeout=20.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            with output_lock:
                if needle in output.decode("utf-8", "replace"):
                    return True
            time.sleep(0.05)
        return False

    def wait_output_after(start, needle, timeout=20.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            with output_lock:
                if needle in output[start:]:
                    return True
            time.sleep(0.05)
        return False

    def wait_exit(pid, timeout=20.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if not alive(pid):
                return True
            time.sleep(0.1)
        return not alive(pid)

    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    conpty.spawn(
        tui_bin,
        ["--home", home, "--client-home", client_home,
         "--server", addr, "--key", key],
        root,
        environment,
    )
    end = time.monotonic() + 20.0
    tui_pid = ""
    while time.monotonic() < end:
        try:
            with open(status, "r", encoding="utf-8") as handle:
                for line in handle:
                    if line.startswith("started "):
                        tui_pid = line.split()[1]
                        break
        except OSError:
            pass
        if tui_pid and alive(tui_pid):
            break
        time.sleep(0.1)
    ok("the real TUI started", bool(tui_pid), status)
    if not tui_pid:
        raise RuntimeError("the TUI did not start")
    recorded.append(tui_pid)
    root_tui_pid = tui_pid
    ok("the startup cover asked for a key", wait_output("press any key"))
    ok("the temporary server answers a real dial", wait_cli())
    server_pid = wait_pid(os.path.join(home, "server.lock"))
    client_pid = wait_pid(os.path.join(client_home, "client.lock"))
    ok("the TUI-owned server and client wrote their locks", bool(server_pid and client_pid))
    if not server_pid or not client_pid:
        raise RuntimeError("the TUI did not start its server/client")
    recorded.extend([server_pid, client_pid])
    old_server_line = command_line(server_pid)
    ok("the server follows the TUI", ("--parent %s" % tui_pid) in old_server_line, old_server_line)

    stage = os.path.join(work, "stage")
    os.makedirs(stage, exist_ok=True)
    for source in (server_bin, client_bin, tui_bin, relay_bin):
        shutil.copy2(source, stage)
    staged_client = os.path.join(stage, os.path.basename(client_bin))
    staged_tui = os.path.join(stage, os.path.basename(tui_bin))

    def request(parts, owner=None, client=None, tui=None, receipt=None, phase=None):
        args = {
            "owner": str(int(tui_pid if owner is None else owner)),
            "parts": parts,
            "client": (client or staged_client).replace("\\", "/"),
            "tui": (tui or staged_tui).replace("\\", "/"),
        }
        if receipt is not None:
            args["receipt"] = receipt.replace("\\", "/")
        if phase is not None:
            args["phase"] = phase.replace("\\", "/")
        answer = cli({"name": "request_evolve", "args": args})
        ok("request_evolve accepted %s" % parts, answer.returncode == 0, answer.stdout)
        if answer.returncode != 0:
            raise RuntimeError("evolve request refused: " + answer.stdout)

    request("client")
    next_client = wait_pid(os.path.join(client_home, "client.lock"), different=client_pid)
    ok("client-only changed the client lock pid", bool(next_client))
    ok("client-only kept the TUI pid", alive(tui_pid))
    ok("client-only kept the server pid", read_pid(os.path.join(home, "server.lock")) == server_pid)
    ok("the old client supervises its successor", alive(client_pid))
    if next_client:
        recorded.append(next_client)
        client_pid = next_client
        ok(
            "the successor client completed its UDP handshake",
            tui_live.wait_for_text(
                os.path.join(home, "server.log"), "pid-%s" % next_client, 10.0, []
            ),
        )

    def ui_handoff(label, cover_visible):
        global tui_pid, client_pid, server_pid
        with output_lock:
            ui_output = len(output)
        predecessor = tui_pid
        request("ui")
        next_tui = wait_child(predecessor, "gongga-tui.exe", different=predecessor)
        ok("%s started a successor TUI" % label, bool(next_tui))
        next_client = wait_pid(os.path.join(client_home, "client.lock"), different=client_pid)
        ok("%s changed the client lock pid" % label, bool(next_client))
        next_server = wait_pid(os.path.join(home, "server.lock"), different=server_pid)
        ok("%s restarted the server it owned" % label, bool(next_server))
        ok("%s kept the old TUI as supervisor" % label, alive(predecessor))
        if next_tui:
            recorded.append(next_tui)
            line = command_line(next_tui)
            if cover_visible:
                ok("%s kept the cover visible" % label, "--no_cover" not in line and "--no-cover" not in line, line)
                ok("%s redrew the cover without a key" % label, wait_output_after(ui_output, b"press any key"))
            else:
                ok("%s kept the dismissed cover closed" % label, "--no_cover" in line or "--no-cover" in line, line)
                ok("%s drew its first frame without a key" % label, wait_output_after(ui_output, b"gongga \xc2\xb7 connecting"))
            with output_lock:
                handoff_output = bytes(output[ui_output:])
            ok(
                "%s never restored the shell buffer" % label,
                b"\x1b[?1049l" not in handoff_output
                and b"\x1b[?47l" not in handoff_output,
            )
        if next_client:
            recorded.append(next_client)
            client_pid = next_client
        if next_server:
            recorded.append(next_server)
            server_pid = next_server
            line = command_line(next_server)
            ok(
                "%s kept the old server binary" % label,
                server_bin.lower().replace("\\", "/") in line.lower().replace("\\", "/"),
                line,
            )
            ok("%s follows the new TUI" % label, ("--parent %s" % next_tui) in line, line)
        if next_tui:
            tui_pid = next_tui

    ui_handoff("UI with cover", True)
    with output_lock:
        cover_output = len(output)
    conpty.write(b"x")
    ok("a key dismisses the inherited cover", wait_output_after(cover_output, b"Ctrl+Q"))
    ui_handoff("UI without cover", False)
    ok(
        "the outer TUI supervisor is a TUI ancestor of the active leaf",
        alive(root_tui_pid) and root_tui_pid != tui_pid and child_pid(root_tui_pid, "gongga-tui.exe"),
    )

    probe = subprocess.run(
        [server_bin, "--protocol-version"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    ok(
        "server --protocol-version answers without a home",
        probe.returncode == 0 and probe.stdout.strip().isdigit(),
        probe.stdout + probe.stderr,
    )

    # Scenario: the caller names the outermost TUI supervisor as owner, not the active leaf.
    outer_receipt = os.path.join(work, "outer-owner-receipt.json")
    prior_client = client_pid
    request("client", owner=root_tui_pid, receipt=outer_receipt)
    outer_ok = read_receipt(outer_receipt)
    next_client = wait_pid(os.path.join(client_home, "client.lock"), different=prior_client)
    ok("outer-owner handoff wrote an ok receipt", outer_ok.get("ok") is True, str(outer_ok))
    ok(
        "outer-owner receipt pid is a live process and names the new client lock",
        bool(next_client) and alive(str(outer_ok.get("pid", ""))) and int(outer_ok["pid"]) == int(next_client),
        str(outer_ok),
    )
    ok("outer-owner handoff kept the active leaf TUI pid", alive(tui_pid))
    ok("outer-owner handoff kept the server pid", read_pid(os.path.join(home, "server.lock")) == server_pid)
    if next_client:
        recorded.append(next_client)
        client_pid = next_client

    # Scenario: a staged client that exits at once must leave the old client, its lock and its window.
    fail_stage = os.path.join(work, "fail-stage")
    os.makedirs(fail_stage, exist_ok=True)
    # The server binary given client argv rejects them in clap and exits non-zero at once.
    shutil.copy2(server_bin, os.path.join(fail_stage, os.path.basename(client_bin)))
    fail_client = os.path.join(fail_stage, os.path.basename(client_bin))
    shutil.copy2(staged_tui, os.path.join(fail_stage, os.path.basename(tui_bin)))
    fail_tui = os.path.join(fail_stage, os.path.basename(tui_bin))
    fail_receipt = os.path.join(work, "failed-client-receipt.json")
    stable_client = client_pid
    request("client", owner=root_tui_pid, client=fail_client, tui=fail_tui, receipt=fail_receipt)
    failed = read_receipt(fail_receipt)
    ok("the failed handoff wrote a failure receipt", failed.get("ok") is False, str(failed))
    ok("the failed handoff kept the old client alive", alive(stable_client))
    lock_path = os.path.join(client_home, "client.lock")
    lock_end = time.monotonic() + 10.0
    while time.monotonic() < lock_end and read_pid(lock_path) != stable_client:
        time.sleep(0.1)
    ok(
        "the failed handoff reclaimed client.lock for the old client",
        read_pid(lock_path) == stable_client and alive(stable_client),
        read_pid(lock_path),
    )
    ok("the failed handoff kept the TUI alive", alive(tui_pid) and alive(root_tui_pid))
    ok("the failed handoff kept the server pid", read_pid(os.path.join(home, "server.lock")) == server_pid)

    # Scenario: the same window can still hand off after the failed attempt.
    after_receipt = os.path.join(work, "after-failure-receipt.json")
    request("client", owner=root_tui_pid, receipt=after_receipt)
    after_ok = read_receipt(after_receipt)
    recovered_client = wait_pid(os.path.join(client_home, "client.lock"), different=stable_client)
    ok("a handoff after the failure succeeded", after_ok.get("ok") is True and bool(recovered_client), str(after_ok))
    if recovered_client:
        recorded.append(recovered_client)
        client_pid = recovered_client

    # Scenario: a UI-only handoff that carries the phase baton and the lease an
    # `evolve swap` for parts client,ui publishes. The old server dies with that
    # handoff, so the successor server settles the baton, releases the lease and
    # notices the session the swap named.
    notice_session = "evolve-notice"
    created = cli(
        {
            "name": "new_session",
            "args": {
                "id": notice_session,
                "config": {"model_config": {"model": "fake/flash-fake"}},
            },
        }
    )
    ok("the notice session was created", created.returncode == 0, created.stdout)
    notice_stamp = "20260101-000000"
    notice_run = os.path.join(work, "notice-run")
    os.makedirs(os.path.join(notice_run, "evolve-lease"), exist_ok=True)
    with open(os.path.join(notice_run, "evolve-lease", "stamp"), "w", encoding="utf-8") as handle:
        handle.write(notice_stamp + "\n")
    notice_phase = os.path.join(notice_run, "evolve-%s-phase.json" % notice_stamp)
    with open(notice_phase, "w", encoding="utf-8") as handle:
        json.dump(
            {
                "session": notice_session,
                "steps": [{"phase": "requested", "pid": 1, "detail": "selftest"}],
            },
            handle,
        )
    notice_receipt = os.path.join(work, "notice-receipt.json")
    prior_tui, prior_client, prior_server = tui_pid, client_pid, server_pid
    request("ui", receipt=notice_receipt, phase=notice_phase)
    next_tui = wait_child(prior_tui, "gongga-tui.exe", different=prior_tui)
    next_client = wait_pid(os.path.join(client_home, "client.lock"), different=prior_client)
    next_server = wait_pid(os.path.join(home, "server.lock"), different=prior_server)
    ok(
        "the notice handoff replaced the window, its client and its server",
        bool(next_tui and next_client and next_server),
        "%s %s %s" % (next_tui, next_client, next_server),
    )
    if next_tui:
        recorded.append(next_tui)
        tui_pid = next_tui
    if next_client:
        recorded.append(next_client)
        client_pid = next_client
    if next_server:
        recorded.append(next_server)
        server_pid = next_server

    def phase_reached(name):
        try:
            with open(notice_phase, "r", encoding="utf-8") as handle:
                return any(step.get("phase") == name for step in json.load(handle).get("steps", []))
        except (OSError, ValueError):
            return False

    def noticed():
        try:
            con = sqlite3.connect(
                "file:%s?mode=ro" % os.path.join(home, "gongga.db").replace("\\", "/"), uri=True
            )
        except sqlite3.Error:
            return False
        try:
            row = con.execute(
                "select count(*) from messages m join sessions s on s.id = m.session_id"
                " where s.name = ? and m.content like '%handover settled%'",
                (notice_session,),
            ).fetchone()
        except sqlite3.Error:
            return False
        finally:
            con.close()
        return bool(row and row[0])

    end = time.monotonic() + 20.0
    while time.monotonic() < end and not (phase_reached("settled") and noticed()):
        time.sleep(0.1)
    ok("the successor server settled the handoff baton", phase_reached("settled"))
    ok(
        "the successor server released the handoff lease",
        not os.path.isdir(os.path.join(notice_run, "evolve-lease")),
    )
    ok("the successor server noticed the session the handoff named", noticed())

    if tui_pid:
        conpty.write(b"\x11")
        ok("the successor TUI reads terminal input", wait_exit(tui_pid))
except Exception:
    traceback.print_exc()
    ok("the scenarios completed without an exception", False)
finally:
    with open(os.path.join(work, "tui.out"), "wb") as handle:
        handle.write(output)
    reader_stop.set()
    if conpty is not None:
        try:
            conpty.close()
        except Exception as error:
            print("warning: closing pseudo-console: %s" % error, file=sys.stderr)
    if reader is not None:
        reader.join(timeout=2)
    end = time.monotonic() + 10.0
    while time.monotonic() < end and any(alive(pid) for pid in recorded):
        time.sleep(0.1)
    for pid in reversed(recorded):
        if alive(pid):
            subprocess.run(["taskkill", "/PID", pid, "/T", "/F"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.5)
    if not os.environ.get("KEEP_EVOLVE_SELFTEST"):
        shutil.rmtree(work, ignore_errors=True)

if all(checks):
    sha = subprocess.check_output(["git", "-C", root, "describe", "--always", "--dirty"], text=True).strip()
    print("PASS · client-ui-evolve · %s" % sha)
    sys.exit(0)
print("FAIL · client-ui-evolve · %d check(s)" % sum(not passed for passed in checks))
sys.exit(1)
PY
