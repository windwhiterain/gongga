#!/usr/bin/env bash
# Cross-protocol evolution, interruption rollback, non-server refusal, and the
# fetched-content protocol gate, on real processes and a temporary home.
#
# One temporary home, one real TUI, one old build (protocol 10, supplied through
# GONGGA_OLD_BIN) and one new build (the checkout built in target/debug):
#
#   1. old server + old TUI + new staged pair cross a wire protocol boundary:
#      ready receipt -> committed -> served -> settled, with no mismatch Error
#      storm in the window.
#   2. a new server whose owner dies before ready keeps the old server and the
#      waiter does not take the home.
#   3. a client/UI-only swap to a staged build of another wire protocol is
#      refused and leaves the server alone.
#   4. update_ship fetches content of a newer protocol and settles the working
#      tree on the newest commit of this build's protocol.
#
# Readings come from server.lock, the greeting/CLI door, the phase/receipt
# files and the real process table; never `$!`. One verdict line at the end.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
if [[ -z "${GONGGA_OLD_BIN:-}" ]]; then
  echo "set GONGGA_OLD_BIN to a protocol-10 build directory (e.g. built from git history 22e01266)" >&2
  exit 1
fi
old_bin=$(cygpath -m "$GONGGA_OLD_BIN")
[[ -x "$old_bin/gongga-server.exe" || -x "$old_bin/gongga-server" ]] || {
  echo "GONGGA_OLD_BIN has no gongga-server: $old_bin" >&2
  exit 1
}
work="$root/.dev/selftest/evolve-cross-defects-$$"
mkdir -p "$work"
work=$(cygpath -m "$work")
win_root=$(cygpath -m "$root")
started=$(date +%s)

uv run --no-project python - "$win_root" "$work" "$bin" "$old_bin" <<'PY'
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import traceback

root, work, bin_dir, old_dir = sys.argv[1:5]
scripts = os.path.join(root, "scripts")
sys.path.insert(0, scripts)
import tui_live

if not os.path.isdir(os.path.join(root, "ship")) or not os.listdir(os.path.join(root, "ship")):
    common = subprocess.check_output(
        ["git", "-C", root, "rev-parse", "--path-format=absolute", "--git-common-dir"],
        text=True,
    ).strip()
    tui_live.ROOT = os.path.dirname(common)
ship_src = os.path.join(tui_live.ROOT, "ship")

def program(directory, stem):
    for suffix in (".exe", ""):
        path = os.path.join(directory, stem + suffix)
        if os.path.isfile(path):
            return path
    raise RuntimeError("no %s in %s" % (stem, directory))

server_bin = program(bin_dir, "gongga-server")
client_bin = program(bin_dir, "gongga-client")
tui_bin = program(bin_dir, "gongga-tui")
relay_bin = program(bin_dir, "gongga-relay")
old_server = program(old_dir, "gongga-server")
old_client = program(old_dir, "gongga-client")
old_tui = program(old_dir, "gongga-tui")
old_relay = program(old_dir, "gongga-relay")

checks = []

def ok(name, passed, detail=""):
    checks.append(bool(passed))
    print(("  ok   " if passed else "  FAIL ") + name + ((" -- " + detail) if detail and not passed else ""))

def alive(pid):
    if not pid:
        return False
    result = subprocess.run(
        ["tasklist", "/FI", "PID eq %s" % int(pid), "/NH"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return str(pid) in result.stdout

def read_text(path):
    try:
        with open(path, "r", encoding="utf-8") as handle:
            return handle.read()
    except OSError:
        return ""

def read_pid(path):
    return read_text(path).strip()

def wait_pid(path, timeout=25.0, different=None):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        pid = read_pid(path)
        if pid.isdigit() and pid != different and alive(pid):
            return pid
        time.sleep(0.1)
    return ""

def powershell(command):
    return subprocess.run(
        ["powershell", "-NoProfile", "-Command", command],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    ).stdout.strip()

def child_pid(parent, name):
    said = powershell(
        "(Get-CimInstance Win32_Process -Filter \"Name='%s'\") | "
        "Where-Object { $_.ParentProcessId -eq %s } | ForEach-Object { $_.ProcessId }"
        % (name, int(parent))
    )
    for word in said.split():
        if word.isdigit() and alive(word):
            return word
    return ""

def process_by_name(name, command_needle=None):
    said = powershell(
        "(Get-CimInstance Win32_Process -Filter \"Name='%s'\") | "
        "ForEach-Object { \"$($_.ProcessId)|$($_.CommandLine)\" }" % name
    )
    for line in said.splitlines():
        pid, _, command = line.partition("|")
        pid = pid.strip()
        if not pid.isdigit() or not alive(pid):
            continue
        if command_needle and command_needle.lower() not in command.lower():
            continue
        return pid
    return ""

def command_line(pid):
    return powershell(
        "(Get-CimInstance Win32_Process -Filter 'ProcessId=%s').CommandLine" % int(pid)
    )

def image_path(pid):
    return powershell(
        "(Get-CimInstance Win32_Process -Filter 'ProcessId=%s').ExecutablePath" % int(pid)
    )

def git(repo, *args):
    return subprocess.run(
        ["git", "-C", repo] + list(args),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

def git_clone(*args):
    return subprocess.run(
        ["git"] + list(args),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

def cli(home, key, payload, session=None, timeout=30):
    env = dict(os.environ)
    if session:
        env["GONGGA_SESSION"] = session
    return subprocess.run(
        ["bash", os.path.join(home, "bin", "gongga-cli"), "--home", home,
         "--server", read_pid(os.path.join(home, "server.http")),
         "--key", key, json.dumps(payload)],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=timeout,
        env=env,
    )

def wait_cli(home, key, timeout=40.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if os.path.exists(os.path.join(home, "bin", "gongga-cli")) and read_pid(os.path.join(home, "server.http")):
            answer = cli(home, key, {"name": "ls_session", "args": {"path": "/"}}, timeout=10)
            if answer.returncode == 0:
                return True
        time.sleep(0.15)
    return False

def read_json(path, timeout=10.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            with open(path, "r", encoding="utf-8") as handle:
                value = json.load(handle)
            if isinstance(value, dict):
                return value
        except (OSError, ValueError):
            pass
        time.sleep(0.1)
    return {}

def phase_steps(path):
    value = read_json(path, 0.1)
    steps = value.get("steps") if isinstance(value.get("steps"), list) else []
    return [step.get("phase") for step in steps if isinstance(step, dict)]

def wait_phase(path, wanted, timeout=45.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        steps = phase_steps(path)
        if wanted in steps:
            return steps
        time.sleep(0.1)
    return phase_steps(path)

def notice_text(value):
    return json.dumps(value, ensure_ascii=False)

started_at = time.monotonic()
recorded = []
conpty = None
reader = None
reader_stop = threading.Event()
output = bytearray()
output_lock = threading.Lock()
holder = None
fake_tui = None

def kill_pid(pid):
    if pid and alive(pid):
        subprocess.run(["taskkill", "/PID", str(int(pid)), "/F"],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

def stop_server(home):
    worker = read_pid(os.path.join(home, "server.lock"))
    if not worker.isdigit():
        return
    parent = powershell(
        "(Get-CimInstance Win32_Process -Filter 'ProcessId=%s').ParentProcessId" % int(worker)
    )
    if parent.isdigit() and alive(parent) and "gongga-server" in image_path(parent).lower():
        kill_pid(parent)
    kill_pid(worker)

def make_roster(path, env_name):
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(
            '''[[provider]]
id = "fake"
name = "Fake"
key_env = "%s"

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
''' % env_name
        )

def stage_and_wait(home, key, session, run_dir, parts, owner=None, timeout=240.0):
    args = {"verb": "stage", "root": root, "parts": parts}
    if owner:
        args["owner"] = str(owner)
    answer = cli(home, key, {"name": "evolve", "args": args}, session=session)
    said = answer.stdout
    match = re.search(r"evolve swap (\d{8}-\d{6})", said)
    stamp = match.group(1) if match else ""
    end = time.monotonic() + timeout
    while time.monotonic() < end and not stamp:
        if os.path.exists(os.path.join(run_dir, "evolve-current")):
            stamp = read_text(os.path.join(run_dir, "evolve-current")).strip()
            if stamp:
                break
        time.sleep(0.2)
    if not stamp:
        raise RuntimeError("stage did not name a stamp: " + said)
    manifest = os.path.join(run_dir, "evolve-%s.txt" % stamp)
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if os.path.isfile(manifest):
            staged = os.path.join(run_dir, "evolve-%s" % stamp, os.path.basename(server_bin))
            if os.path.isfile(staged):
                return stamp
        time.sleep(0.25)
    trajectory = cli(home, key, {"name": "get_trajectory", "args": {"session": session, "range": "1:"}},
                     session=session, timeout=10).stdout
    raise RuntimeError("stage never wrote its manifest/binaries: " + said + "\n" + trajectory[-4000:])

try:
    # Content protocols are derived, not hardcoded: the new build reads whatever
    # this checkout's manifest declares; the old protocol-10 build (22e01266) reads
    # content 52. The content repo's tip must speak the new build's protocol.
    new_proto = int(re.search(
        r"(?m)^protocol\s*=\s*(\d+)\s*$",
        read_text(os.path.join(root, "crates", "server", "ship.toml")),
    ).group(1))
    old_proto = 52
    next_proto = new_proto + 1
    content = os.path.join(work, "content")
    r = git_clone("clone", "-q", "--shared", ship_src, content)
    ok("a local content repository was cloned", r.returncode == 0, r.stderr)
    commits = subprocess.check_output(
        ["git", "-C", ship_src, "rev-list", "main"], text=True
    ).split()
    c_new = commits[0]
    ok(
        "the content tip speaks the new build's protocol %d" % new_proto,
        re.search(r"(?m)^protocol\s*=\s*%d\s*$" % new_proto,
                  git(ship_src, "show", "%s:ship.toml" % c_new).stdout) is not None,
    )
    c_old = ""
    for commit in commits:
        shown = git(ship_src, "show", "%s:ship.toml" % commit)
        if shown.returncode == 0 and re.search(r"(?m)^protocol\s*=\s*%d\s*$" % old_proto, shown.stdout):
            c_old = commit
            break
    ok("history holds a protocol-%d content commit" % old_proto, bool(c_old))
    git(content, "checkout", "-q", "-B", "main", c_old)

    # ---- Scenario 1: old protocol-10 server + TUI evolve to the staged new build
    home1 = os.path.join(work, "home1")
    client_home1 = os.path.join(work, "client-home1")
    run1 = os.path.join(work, "evolve-run1")
    os.makedirs(home1, exist_ok=True)
    os.makedirs(client_home1, exist_ok=True)
    os.makedirs(run1, exist_ok=True)
    r = git_clone("clone", "-q", content, os.path.join(home1, "ship"))
    ok("the old home's content tree cloned at protocol %d" % old_proto, r.returncode == 0, r.stderr)
    port1 = tui_live.free_port("udp")
    addr1 = "127.0.0.1:%d" % port1
    key1 = "evolve-cross-1"
    roster1 = os.path.join(work, "roster1.toml")
    make_roster(roster1, "EVOLVE_CROSS_KEY1")
    env1 = tui_live._child_environment({
        "GONGGA_HOME": home1,
        "GONGGA_CLIENT_HOME": client_home1,
        "GONGGA_PROVIDERS_CATALOG": roster1,
        "GONGGA_MODEL": "fake/flash-fake",
        "EVOLVE_CROSS_KEY1": "sk-fake",
        "GONGGA_SHIP_URL": content,
        "GONGGA_EVOLVE_RUN": run1,
        "GONGGA_TUI_DEBUG_KEYS": os.path.join(work, "keys1.log"),
    })

    bridge = os.path.join(work, "pty_bridge.py")
    status = os.path.join(work, "tui1.status")
    tui_live.write_bridge(bridge)
    conpty = tui_live.ConPty(100, 30, bridge, [sys.executable], status)

    def drain():
        while not reader_stop.is_set():
            try:
                _, data = conpty.read()
                with output_lock:
                    output.extend(data)
            except Exception:
                return

    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    conpty.spawn(old_tui, ["--home", home1, "--client-home", client_home1,
                           "--server", addr1, "--key", key1], root, env1)
    end = time.monotonic() + 25.0
    old_tui_pid = ""
    while time.monotonic() < end:
        for line in read_text(status).splitlines():
            if line.startswith("started "):
                old_tui_pid = line.split()[1]
        if old_tui_pid and alive(old_tui_pid):
            break
        time.sleep(0.1)
    ok("the old protocol-10 TUI started", bool(old_tui_pid))
    if not old_tui_pid:
        raise RuntimeError("old TUI did not start")
    recorded.append(old_tui_pid)
    ok("the old server answers a real dial", wait_cli(home1, key1))
    cli(home1, key1, {"name": "new_session", "args": {"id": "evolve-cross",
                                                       "config": {"model_config": {"model": "fake/flash-fake"}}}})
    old_server_pid = wait_pid(os.path.join(home1, "server.lock"))
    ok("the old server wrote server.lock", bool(old_server_pid))
    if not old_server_pid:
        raise RuntimeError("old server did not start")
    recorded.append(old_server_pid)
    ok(
        "the running server is the old protocol-10 binary",
        "gongga-server" in image_path(old_server_pid).lower()
        and subprocess.run([old_server, "--protocol-version"], stdout=subprocess.PIPE, text=True).stdout.strip() == "10",
    )

    # Publish the new content protocol before the swap, as a content-first publish.
    git(content, "reset", "--hard", c_new)
    ok(
        "content tip now speaks protocol %d" % new_proto,
        re.search(r"(?m)^protocol\s*=\s*%d\s*$" % new_proto, git(content, "show", "main:ship.toml").stdout) is not None,
    )

    stamp1 = stage_and_wait(home1, key1, "evolve-cross", run1, ["server", "ui"])
    ok("the old server staged the new build for server+ui", bool(stamp1))
    with output_lock:
        swap_mark = len(output)
    answer = cli(home1, key1, {"name": "evolve", "args": {"verb": "swap", "stamp": stamp1, "root": root}},
                 session="evolve-cross")
    ok("swap answered a receipt", answer.returncode == 0 and "started in the background" in answer.stdout, answer.stdout)

    new_server_pid = ""
    end = time.monotonic() + 90.0
    while time.monotonic() < end:
        pid = read_pid(os.path.join(home1, "server.lock"))
        if pid.isdigit() and pid != old_server_pid and alive(pid) and wait_cli(home1, key1, 5):
            new_server_pid = pid
            break
        time.sleep(0.25)
    ok("the successor server took the home", bool(new_server_pid))
    old_alive = alive(old_server_pid)
    if new_server_pid:
        recorded.append(new_server_pid)
        ok(
            "the successor runs the staged binary",
            os.path.basename(os.path.dirname(image_path(new_server_pid))).startswith("evolve-" + stamp1)
            or ("evolve-" + stamp1) in image_path(new_server_pid).replace("\\", "/"),
            image_path(new_server_pid),
        )
    phase1 = os.path.join(run1, "evolve-%s-phase.json" % stamp1)
    steps = wait_phase(phase1, "settled", 45.0)
    ok(
        "the cross-protocol handoff recorded requested/ready/committed/served/settled",
        all(step in steps for step in ("requested", "ready", "committed", "served", "settled")),
        str(steps),
    )
    receipt = read_json(os.path.join(run1, "evolve-%s-receipt.json" % stamp1), 1.0)
    ok(
        "the ready receipt names a live pid",
        receipt.get("ok") is True and alive(str(receipt.get("pid", ""))),
        str(receipt),
    )
    next_tui = child_pid(old_tui_pid, os.path.basename(tui_bin))
    ok("the window handed over to a successor TUI", bool(next_tui) and alive(next_tui))
    if next_tui:
        recorded.append(next_tui)
    with output_lock:
        handoff_output = bytes(output[swap_mark:]).decode("utf-8", "replace")
    ok("no wire protocol mismatch Error note flooded the window",
       "wire protocol mismatch" not in handoff_output and "still trying" not in handoff_output,
       handoff_output[-400:])
    server1 = new_server_pid
    tui1 = next_tui

    # ---- Scenario 2: owner death before ready rolls back the old server
    home2 = os.path.join(work, "home2")
    client_home2 = os.path.join(work, "client-home2")
    run2 = os.path.join(work, "evolve-run2")
    os.makedirs(home2, exist_ok=True)
    os.makedirs(client_home2, exist_ok=True)
    os.makedirs(run2, exist_ok=True)
    r = git_clone("clone", "-q", content, os.path.join(home2, "ship"))
    ok("the rollback home's content tree cloned at protocol %d" % new_proto, r.returncode == 0, r.stderr)
    port2 = tui_live.free_port("udp")
    key2 = "evolve-cross-2"
    roster2 = os.path.join(work, "roster2.toml")
    make_roster(roster2, "EVOLVE_CROSS_KEY2")
    env2 = tui_live._child_environment({
        "GONGGA_HOME": home2,
        "GONGGA_CLIENT_HOME": client_home2,
        "GONGGA_PROVIDERS_CATALOG": roster2,
        "GONGGA_MODEL": "fake/flash-fake",
        "EVOLVE_CROSS_KEY2": "sk-fake",
        "GONGGA_SHIP_URL": content,
        "GONGGA_EVOLVE_RUN": run2,
        "GONGGA_KEY": key2,
    })
    holder_exe = os.path.join(work, "holder.exe")
    sleep_exe = shutil.which("sleep.exe") or shutil.which("sleep")
    shutil.copy2(sleep_exe, holder_exe)
    holder = subprocess.Popen([holder_exe, "600"], stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.3)
    holder_pid = process_by_name(os.path.basename(holder_exe))
    ok("a live holder parent started", bool(holder_pid))
    if holder_pid:
        recorded.append(holder_pid)
    with open(os.path.join(work, "server2.log"), "wb") as log:
        subprocess.Popen(
            [server_bin, "--home", home2, "--bind", "127.0.0.1:%d" % port2,
             "--parent", str(holder_pid)],
            cwd=root, env=env2, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
        )
    ok("the rollback-home server answers a real dial", wait_cli(home2, key2))
    cli(home2, key2, {"name": "new_session", "args": {"id": "evolve-cross",
                                                       "config": {"model_config": {"model": "fake/flash-fake"}}}})
    server2_pid = wait_pid(os.path.join(home2, "server.lock"))
    ok("the rollback server wrote server.lock", bool(server2_pid))
    if server2_pid:
        recorded.append(server2_pid)

    fake_dir = os.path.join(work, "fake-tui")
    os.makedirs(fake_dir, exist_ok=True)
    fake_tui = os.path.join(fake_dir, os.path.basename(tui_bin))
    shutil.copy2(sleep_exe, fake_tui)
    fake_proc = subprocess.Popen([fake_tui, "600"], stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.3)
    fake_pid = process_by_name(os.path.basename(fake_tui), "fake-tui")
    ok("a gongga-tui stand-in owner is alive", bool(fake_pid))
    if fake_pid:
        recorded.append(fake_pid)

    stamp2 = stage_and_wait(home2, key2, "evolve-cross", run2, ["server", "client"], owner=fake_pid)
    ok("the new server staged server+client for the fake owner", bool(stamp2))
    answer = cli(home2, key2, {"name": "evolve", "args": {"verb": "swap", "stamp": stamp2, "root": root}},
                 session="evolve-cross")
    ok("rollback swap answered a receipt", answer.returncode == 0, answer.stdout)
    phase2 = os.path.join(run2, "evolve-%s-phase.json" % stamp2)
    wait_phase(phase2, "requested", 20.0)
    kill_pid(fake_pid)
    end = time.monotonic() + 20.0
    while time.monotonic() < end and "failed" not in phase_steps(phase2):
        time.sleep(0.1)
    steps2 = phase_steps(phase2)
    receipt2 = read_json(os.path.join(run2, "evolve-%s-receipt.json" % stamp2), 1.0)
    ok("owner death before ready records failed", "failed" in steps2, str(steps2))
    ok("owner death before ready writes a failure receipt", receipt2.get("ok") is False, str(receipt2))
    ok("owner death before ready does not commit or serve", "committed" not in steps2 and "served" not in steps2, str(steps2))
    ok("the old server stayed alive and answering", alive(server2_pid) and read_pid(os.path.join(home2, "server.lock")) == server2_pid and wait_cli(home2, key2, 5))
    ok("the waiter did not take the home", not os.path.exists(os.path.join(run2, "evolve-%s-launch.served" % stamp2)))
    stop_server(home2)
    kill_pid(holder_pid)

    # ---- Scenario 3: non-server cross-protocol swap refused
    stamp3 = "29990101-000003"
    manifest3 = os.path.join(run1, "evolve-%s.txt" % stamp3)
    with open(manifest3, "w", encoding="utf-8") as handle:
        handle.write(
            "stamp=%s\nstage=%s\nparts=client\nowner=1\nclient=%s\ntui=%s\nserver=%s\nrelay=%s\n"
            % (stamp3, old_dir, old_client, old_tui, old_server, old_relay)
        )
    with open(os.path.join(run1, "evolve-current"), "w", encoding="utf-8") as handle:
        handle.write(stamp3 + "\n")
    lease1 = os.path.join(run1, "evolve-lease")
    if os.path.isdir(lease1):
        shutil.rmtree(lease1, ignore_errors=True)
    answer = cli(home1, key1, {"name": "evolve", "args": {"verb": "swap", "stamp": stamp3, "root": root}},
                 session="evolve-cross")
    phase3 = os.path.join(run1, "evolve-%s-phase.json" % stamp3)
    end = time.monotonic() + 20.0
    while time.monotonic() < end and "failed" not in phase_steps(phase3):
        time.sleep(0.1)
    steps3 = phase_steps(phase3)
    receipt3 = read_json(os.path.join(run1, "evolve-%s-receipt.json" % stamp3), 1.0)
    detail3 = " ".join(
        step.get("detail", "")
        for step in read_json(phase3, 0.1).get("steps", [])
        if isinstance(step, dict)
    )
    ok("non-server cross-protocol swap failed", "failed" in steps3 and receipt3.get("ok") is False, str(steps3))
    ok("its refusal names the non-server protocol rule", "client/UI-only swap cannot cross wire protocols" in detail3, detail3)
    ok("the server was not cancelled", alive(server1) and read_pid(os.path.join(home1, "server.lock")) == server1 and wait_cli(home1, key1, 5))

    # ---- Scenario 4: a fetched content tip of another protocol settles on this build's
    head_before = git(os.path.join(home1, "ship"), "rev-parse", "HEAD").stdout.strip()
    git(content, "checkout", "-q", "main")
    ship_toml = os.path.join(content, "ship.toml")
    text = read_text(ship_toml)
    with open(ship_toml, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(re.sub(r"(?m)^protocol\s*=\s*%d\s*$" % new_proto, "protocol = %d" % next_proto, text))
    git(content, "-c", "user.email=selftest@example", "-c", "user.name=selftest",
        "commit", "-q", "-am", "test: content protocol %d" % next_proto)
    answer = cli(home1, key1, {"name": "update_ship", "args": {}})
    ok("update_ship settles on the newest commit of protocol %d" % new_proto,
       answer.returncode == 0 and "content settled at %s" % c_new[:10] in answer.stdout,
       answer.stdout)
    head_after = git(os.path.join(home1, "ship"), "rev-parse", "HEAD").stdout.strip()
    tree_protocol = ""
    for line in read_text(os.path.join(home1, "ship", "ship.toml")).splitlines():
        if line.strip().startswith("protocol"):
            tree_protocol = line.split("=", 1)[1].strip()
    ok("the working tree is the commit of this build's protocol", head_after == head_before,
       "%s -> %s" % (head_before, head_after))
    ok("the tree still reads protocol %d" % new_proto, tree_protocol == str(new_proto), tree_protocol)
    ok("the server log records the tip of another protocol",
       "the fetched tip speaks another protocol" in read_text(os.path.join(home1, "server.log")))

finally:
    with open(os.path.join(work, "tui.out"), "wb") as handle:
        handle.write(output)
    reader_stop.set()
    if conpty is not None:
        try:
            conpty.close()
        except Exception:
            pass
    if reader is not None:
        reader.join(timeout=2)
    for home in [os.path.join(work, "home1"), os.path.join(work, "home2")]:
        stop_server(home)
    for pid in recorded:
        kill_pid(pid)
    time.sleep(0.5)
    if not os.environ.get("KEEP_EVOLVE_SELFTEST"):
        shutil.rmtree(work, ignore_errors=True)

elapsed = time.monotonic() - started_at
if all(checks):
    sha = subprocess.check_output(["git", "-C", root, "rev-parse", "--short", "HEAD"], text=True).strip()
    print("PASS · evolve-cross-protocol · %.0fs · %s" % (elapsed, sha))
    sys.exit(0)
print("FAIL · evolve-cross-protocol · %.0fs · %d check(s)" % (elapsed, sum(not passed for passed in checks)))
sys.exit(1)
PY
