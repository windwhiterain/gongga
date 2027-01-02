#!/usr/bin/env python3
"""Live-process end-to-end checks for the Rune desktop against a real server.

One server lifetime with an isolated home inside this worktree's .dev/, an
explicit GONGGA_KEY and a local fake OpenAI Responses endpoint. Scenarios:
  1. Live native window: click sticky header, submit pure text via Enter, let the
     fake model call the real `read` tool and answer markdown, capture the OS
     window, then Ctrl+Q and verify the child client is reaped.
  2. Headless window on the same server (real gongga-client): replay the persisted
     turn from SQLite, expand the real call and result, Ctrl+Click a second
     session into a side-by-side pane, and create a third session via typed
     /set_session command. Verify element tree and real SQLite rows.

Processes are killed only by exact recorded pids (server.lock or Popen.pid),
never by image name or broad command-line matching. Temporary homes are removed.
"""

from __future__ import annotations

import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "debug"
STARTED = time.monotonic()
SHA = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True, text=True).stdout.strip()
if subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True).stdout:
    SHA += "-dirty"

STAMP = f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
WORK = ROOT / ".dev" / "desktop-live"
RUN = WORK / STAMP
KEEP = WORK / "last"
VERIFY_DIR = ROOT / ".dev" / "verify"

checks: list[tuple[str, bool, str]] = []
procs: list[subprocess.Popen] = []
recorded_pids: set[int] = set()
server_lock_pid: int | None = None
fake_proc: subprocess.Popen | None = None


def check(name: str, ok: bool, detail: str = "") -> None:
    checks.append((name, bool(ok), detail))
    print(f"  {'ok  ' if ok else 'FAIL'} {name}{(' — ' + detail) if detail and not ok else ''}", flush=True)


def free_udp_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def free_tcp_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def tcp_ready(port: int) -> bool:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=0.3):
            return True
    except OSError:
        return False


def link_or_copy(src: Path, dst: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    if dst.exists():
        dst.unlink()
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)


def run_local_git(args: list[str], cwd: Path | None = None) -> bool:
    r = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)
    return r.returncode == 0


def offline_repo(src: Path, dst: Path) -> None:
    """Local clone so the server's startup fetch origin never uses the network."""
    dst.parent.mkdir(parents=True, exist_ok=True)
    if src.joinpath(".git").exists() and run_local_git(["clone", "-q", "--local", str(src), str(dst)]):
        return
    dst.mkdir(parents=True, exist_ok=True)
    run_local_git(["init", "-q"], cwd=dst)
    run_local_git(["config", "user.name", "desktop-e2e"], cwd=dst)
    run_local_git(["config", "user.email", "desktop-e2e@localhost"], cwd=dst)
    run_local_git(["commit", "-q", "--allow-empty", "-m", "empty"], cwd=dst)
    run_local_git(["remote", "add", "origin", str(dst)], cwd=dst)


def pid_alive(pid: int) -> bool:
    r = subprocess.run(
        ["powershell", "-NoProfile", "-Command", f"(Get-Process -Id {pid} -ErrorAction SilentlyContinue) -ne $null"],
        capture_output=True,
        text=True,
    )
    return r.stdout.strip().lower() == "true"


def kill_pid_exact(pid: int) -> None:
    if pid <= 0 or pid == os.getpid() or not pid_alive(pid):
        return
    out = subprocess.run(
        ["powershell", "-NoProfile", "-Command", f"(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine"],
        capture_output=True,
        text=True,
    ).stdout
    # Never kill a pid whose command line is not our own worktree-local run directory.
    if str(RUN) in out:
        subprocess.run(["taskkill", "/PID", str(pid), "/F"], capture_output=True)


def child_client_pids(client_home_token: str) -> list[int]:
    out = subprocess.run(
        [
            "powershell",
            "-NoProfile",
            "-Command",
            f"(Get-CimInstance Win32_Process | Where-Object {{ $_.Name -eq 'gongga-client.exe' -and $_.CommandLine -like '*{client_home_token}*' }}).ProcessId",
        ],
        capture_output=True,
        text=True,
    )
    pids = []
    for line in out.stdout.splitlines():
        line = line.strip()
        if line.isdigit():
            pids.append(int(line))
    return pids


def capture_window(pid: int, out_png: Path) -> bool:
    ps1 = RUN / "capture.ps1"
    if not ps1.is_file():
        ps1.write_text(
            r"""
param([int]$TargetPid, [string]$Out)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class WinCap {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
}
"@
$p = Get-Process -Id $TargetPid -ErrorAction SilentlyContinue
if ($null -eq $p -or $p.MainWindowHandle -eq [IntPtr]::Zero) { exit 2 }
$r = New-Object WinCap+RECT
[WinCap]::GetWindowRect($p.MainWindowHandle, [ref]$r) | Out-Null
$w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
if ($w -le 0 -or $h -le 0) { exit 3 }
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [WinCap]::PrintWindow($p.MainWindowHandle, $hdc, 2)
$g.ReleaseHdc($hdc)
if (-not $ok) { $g.CopyFromScreen($r.Left, $r.Top, 0, 0, (New-Object System.Drawing.Size $w, $h)) }
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
exit 0
""",
            encoding="utf-8",
        )
    r = subprocess.run(
        ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(ps1), "-TargetPid", str(pid), "-Out", str(out_png)],
        capture_output=True,
        text=True,
    )
    return r.returncode == 0 and out_png.is_file() and out_png.stat().st_size > 10000


def db_query(db: Path, sql: str, params: tuple = ()) -> list[tuple]:
    uri = db.resolve().as_uri() + "?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=2.0)
    try:
        return con.execute(sql, params).fetchall()
    finally:
        con.close()


def http_rpc(http_addr: str, key: str, method: str, path: str, body: dict | None = None) -> tuple[int, dict]:
    import http.client

    conn = http.client.HTTPConnection(http_addr, timeout=10)
    headers = {"Authorization": f"Bearer {key}", "X-Gongga-Session": "", "X-Gongga-Label": "desktop-e2e"}
    payload = None
    if body is not None:
        payload = json.dumps(body, ensure_ascii=False).encode("utf-8")
        headers["Content-Type"] = "application/json"
    try:
        conn.request(method, path, body=payload, headers=headers)
        resp = conn.getresponse()
        raw = resp.read()
        try:
            data = json.loads(raw.decode("utf-8"))
        except ValueError:
            data = {"raw": raw.decode("utf-8", errors="replace")}
        return resp.status, data
    finally:
        conn.close()


def reply_ok(payload: dict) -> bool:
    if isinstance(payload.get("ok"), bool):
        return payload["ok"]
    inner = payload.get("reply")
    if isinstance(inner, dict) and isinstance(inner.get("ok"), bool):
        return inner["ok"]
    return False


def server_cmd(http_addr: str, key: str, payload: dict) -> tuple[int, dict]:
    body = {"name": payload["name"], "args": payload.get("args", {}), "skill": None}
    return http_rpc(http_addr, key, "POST", "/cmd", body)


def load_texts(tree: Path) -> list[str]:
    if not tree.is_file():
        return []
    data = json.loads(tree.read_text(encoding="utf-8"))
    return [e["text"] for e in data.get("elements", []) if isinstance(e.get("text"), str) and e["text"]]


def element_by_key(tree: Path, key: str) -> dict | None:
    if not tree.is_file():
        return None
    data = json.loads(tree.read_text(encoding="utf-8"))
    for e in data.get("elements", []):
        if e.get("key") == key:
            return e
    return None


def main() -> int:
    global server_lock_pid, fake_proc
    for name in ("gongga-server.exe", "gongga-client.exe", "gongga-desktop.exe"):
        if not (BIN / name).is_file():
            print(f"missing {name}; run cargo build -p gongga-server -p gongga-client -p gongga-desktop", file=sys.stderr)
            return 1

    RUN.mkdir(parents=True, exist_ok=False)
    home = RUN / "home"
    client1 = RUN / "client-one"
    client2 = RUN / "client-two"
    for d in (home, client1, client2, RUN / "bin"):
        d.mkdir(parents=True, exist_ok=True)

    common_git = subprocess.run(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, capture_output=True, text=True
    ).stdout.strip()
    main_repo = Path(common_git).parent
    ship_remote = RUN / "ship-remote"
    build_protocol = ""
    for line in (ROOT / "crates" / "server" / "ship.toml").read_text(encoding="utf-8").splitlines():
        if line.strip().startswith("protocol") and "=" in line:
            build_protocol = line.split("=", 1)[1].strip()
            break
    revs = subprocess.run(
        ["git", "-C", str(main_repo / "ship"), "log", "--format=%H", "main", "-n", "80"],
        capture_output=True,
        text=True,
    ).stdout.split()
    ship_commit = None
    for sha in revs:
        show = subprocess.run(
            ["git", "-C", str(main_repo / "ship"), "show", f"{sha}:ship.toml"],
            capture_output=True,
            text=True,
        ).stdout
        for line in show.splitlines():
            if line.strip().startswith("protocol") and "=" in line:
                if line.split("=", 1)[1].strip() == build_protocol:
                    ship_commit = sha
                break
        if ship_commit:
            break
    subprocess.run(["git", "clone", "-q", "--local", "--no-checkout", str(main_repo / "ship"), str(ship_remote)], check=True)
    if ship_commit:
        subprocess.run(["git", "-C", str(ship_remote), "checkout", "-q", "-B", "main", ship_commit], check=True)
    agents_home = RUN / "agents-home"
    offline_repo(main_repo / "gongga-agents", agents_home / "gongga-agents")

    for name in ("gongga-server.exe", "gongga-client.exe", "gongga-desktop.exe"):
        link_or_copy(BIN / name, RUN / "bin" / name)

    sample = RUN / "sample.txt"
    sample.write_text("DESKTOP_LIVE_READ_MARKER_42\nsecond line of sample\n", encoding="utf-8")

    fake_port = free_tcp_port()
    http_port = free_tcp_port()
    udp_port = free_udp_port()
    addr = f"127.0.0.1:{udp_port}"
    http_addr_expected = f"127.0.0.1:{http_port}"
    key = f"desktop-live-{STAMP}"

    roster = RUN / "roster.toml"
    roster.write_text(
        f'''[[provider]]
id = "fake"
name = "Fake"
key_env = "DESKTOP_LIVE_KEY"
cache_ttl_tiers = {{ "5m" = 300, "1h" = 3600 }}

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:{fake_port}/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = {{ input = 0.0, cache_read = 0.0, output = 0.0 }}
''',
        encoding="utf-8",
    )

    base_env = dict(os.environ)
    for k in ("GONGGA_MODEL", "GONGGA_PROVIDER", "GONGGA_BASE_URL", "GONGGA_API_KEY", "GONGGA_API_KEY_ENV",
              "GONGGA_SERVER", "GONGGA_BIND", "GONGGA_SESSION", "GONGGA_CLI", "GONGGA_REMOTE", "GONGGA_REMOTE_CWD"):
        base_env.pop(k, None)
    base_env.update({
        "GONGGA_PROVIDERS_CATALOG": str(roster),
        "DESKTOP_LIVE_KEY": "sk-fake",
        "GONGGA_KEY": key,
        "GONGGA_AGENTS_HOME": str(agents_home),
        "GONGGA_AGENTS_DIR": str(agents_home / "gongga-agents"),
        "GONGGA_HOME": str(home),
        "GONGGA_HTTP_BIND": http_addr_expected,
        "GONGGA_SHIP_URL": str(ship_remote),
    })

    fake_log = (RUN / "fake-llm.log").open("wb")
    fake_env = dict(
        base_env,
        FAKE_LLM_TOOL="read",
        FAKE_LLM_TOOL_ARGS=json.dumps({"path": str(sample)}),
        FAKE_LLM_SLOW_PIECES="## Live desktop answer\n\nThe read result arrived with **bold** and `code`.",
        FAKE_LLM_SLOW_PAUSE="0.05",
    )
    fake_proc = subprocess.Popen(
        [sys.executable, str(ROOT / "scripts" / "fake_llm.py"), str(fake_port)],
        env=fake_env,
        stdout=fake_log,
        stderr=subprocess.STDOUT,
    )
    recorded_pids.add(fake_proc.pid)
    (RUN / "fake.pid").write_text(str(fake_proc.pid), encoding="utf-8")
    fake_deadline = time.time() + 20
    while time.time() < fake_deadline and not tcp_ready(fake_port):
        time.sleep(0.1)
    check("fake LLM endpoint dialed on TCP", tcp_ready(fake_port))

    server_log = (RUN / "server.log").open("wb")
    server_proc = subprocess.Popen(
        [str(RUN / "bin" / "gongga-server.exe"), "--home", str(home), "--bind", addr, "--log", "info"],
        env=base_env,
        cwd=str(ROOT),
        stdout=server_log,
        stderr=subprocess.STDOUT,
    )
    recorded_pids.add(server_proc.pid)
    (RUN / "server-spawn.pid").write_text(str(server_proc.pid), encoding="utf-8")
    assert home.resolve().is_relative_to((ROOT / ".dev").resolve()), "server home must be worktree-local"

    deadline = time.time() + 45
    log_path = RUN / "server.log"
    listening_line = ""
    while time.time() < deadline:
        text = log_path.read_text(encoding="utf-8", errors="replace") if log_path.is_file() else ""
        for line in text.splitlines():
            if f"listening (UDP) local={addr}" in line:
                listening_line = line
        if server_proc.poll() is not None:
            break
        if listening_line and (home / "server.lock").is_file() and (home / "server.http").is_file():
            break
        time.sleep(0.2)
    if not listening_line or server_proc.poll() is not None:
        tail = log_path.read_text(encoding="utf-8", errors="replace")[-3000:] if log_path.is_file() else ""
        raise RuntimeError(f"server did not bind UDP; exit={server_proc.poll()}\n{tail}")
    http_file = home / "server.http"
    http_addr = http_file.read_text(encoding="utf-8").strip() if http_file.is_file() else ""
    hello_status = 0
    if http_addr:
        try:
            hello_status, _ = http_rpc(http_addr, key, "GET", "/hello")
        except OSError:
            hello_status = 0
    check("server logged real UDP listener line and answered HTTP /hello", bool(listening_line) and hello_status == 200, f"http={http_addr} hello={hello_status}")
    lock_path = home / "server.lock"
    if lock_path.is_file():
        server_lock_pid = int(lock_path.read_text(encoding="utf-8").strip())
        recorded_pids.add(server_lock_pid)

    model_cfg = {"model_config": {"model": "fake/flash-fake"}}
    s1, r1 = server_cmd(http_addr, key, {"name": "set_session", "args": {"id": "e2e/alpha", "config": model_cfg}})
    s2, r2 = server_cmd(http_addr, key, {"name": "set_session", "args": {"id": "e2e/beta", "config": model_cfg}})
    check(
        "two sessions created via real server HTTP command",
        s1 == 200 and s2 == 200 and reply_ok(r1) and reply_ok(r2),
        f"status={s1},{s2} body={str(r1)[:300]}",
    )

    client1.joinpath("client.toml").write_text(
        '[[render_session]]\nname = "e2e/alpha"\nvalue = "true"\n', encoding="utf-8"
    )
    client2.joinpath("client.toml").write_text(
        '[[render_session]]\nname = "e2e/alpha"\nvalue = "true"\n', encoding="utf-8"
    )

    # Scenario 1: live native window, real keyboard/tap script, SQLite and screenshot.
    live_script = [
        {"t": 3.0, "type": "tap", "key": "sticky-header-e2e/alpha"},
        {"t": 3.8, "focus_key": "composer"},
        {"t": 4.2, "type": "type", "text": "Read the sample file and answer", "every": 0.01},
        {"t": 5.0, "type": "key", "name": "Enter"},
        {"t": 9.5, "type": "move", "x": 8, "y": 8},
        {"t": 19.0, "type": "key", "name": "q", "cmd": True},
    ]
    live_script_path = RUN / "live-script.json"
    live_script_path.write_text(json.dumps(live_script), encoding="utf-8")
    live_log_path = RUN / "desktop-live.log"
    live_log = live_log_path.open("wb")
    t_desktop = time.monotonic()
    live_desktop = subprocess.Popen(
        [
            str(RUN / "bin" / "gongga-desktop.exe"),
            "--home", str(home),
            "--server", addr,
            "--key", key,
            "--client-home", str(client1),
            "--client_only",
            "--window-script", str(live_script_path),
            "--size", "1360x900",
        ],
        env=base_env,
        cwd=str(RUN),
        stdout=live_log,
        stderr=subprocess.STDOUT,
    )
    procs.append(server_proc)
    procs.append(live_desktop)
    recorded_pids.add(live_desktop.pid)
    (RUN / "desktop.pid").write_text(str(live_desktop.pid), encoding="utf-8")

    db = home / "gongga.db"
    child_pids: list[int] = []
    turn_done = False
    turn_deadline = time.time() + 35
    while time.time() < turn_deadline:
        if live_desktop.poll() is not None:
            break
        if not child_pids:
            child_pids = child_client_pids(str(client1))
            recorded_pids.update(child_pids)
        if time.monotonic() - t_desktop > 5.0:
            try:
                tool_rows = db_query(db, "SELECT finished_at, output FROM tool_calls WHERE name = 'read'")
                msg_rows = db_query(db, "SELECT display FROM messages WHERE display LIKE ?", ("%Live desktop answer%",))
                if tool_rows and msg_rows and any(r[0] is not None and "DESKTOP_LIVE_READ_MARKER_42" in (r[1] or "") for r in tool_rows):
                    turn_done = True
                    break
            except sqlite3.Error:
                pass
        time.sleep(0.3)

    check("live window spawned one real child client on our client-home", len(child_pids) >= 1, f"child_pids={child_pids}")
    check("real turn ran read tool and stored markdown answer in SQLite", turn_done, f"elapsed={time.monotonic()-t_desktop:.1f}s")

    # Give the window a moment past the last frame, then capture the live OS window.
    shot1 = RUN / "live-transcript.png"
    shot_ok = False
    if live_desktop.poll() is None and time.monotonic() - t_desktop < 15.0:
        time.sleep(1.5)
        shot_ok = capture_window(live_desktop.pid, shot1)
    check("live native window screenshot captured", shot_ok)
    if not turn_done and log_path.is_file():
        print(log_path.read_text(encoding="utf-8", errors="replace")[-2500:])

    try:
        live_code = live_desktop.wait(timeout=30)
    except subprocess.TimeoutExpired:
        live_code = -999
    check("Ctrl+Q on live window exits desktop with code 0", live_code == 0, f"exit={live_code}")
    if live_code != 0 and live_log_path.is_file():
        print(live_log_path.read_text(encoding="utf-8", errors="replace")[-3000:])

    orphans = [p for p in child_pids if pid_alive(p)]
    check("client child processes reaped after desktop exit (no orphans)", not orphans, f"still_alive={orphans}")

    # Scenario 2: headless desktops with real gongga-client children on the same server.
    def run_real_headless(name: str, script: list) -> tuple[int, Path, Path]:
        c_home = RUN / f"c-home-{name}"
        c_home.mkdir(parents=True, exist_ok=True)
        c_home.joinpath("client.toml").write_text(
            '[[render_session]]\nname = "e2e/alpha"\nvalue = "true"\n', encoding="utf-8"
        )
        s_path = RUN / f"{name}-script.json"
        s_path.write_text(json.dumps(script), encoding="utf-8")
        png = RUN / f"{name}.png"
        tree = RUN / f"{name}.json"
        log_path = RUN / f"{name}.log"
        log_file = log_path.open("wb")
        proc = subprocess.Popen(
            [
                str(RUN / "bin" / "gongga-desktop.exe"),
                "--home", str(home),
                "--server", addr,
                "--key", key,
                "--client-home", str(c_home),
                "--client_only",
                "--script", str(s_path),
                "--realtime",
                "--snap", str(png),
                "--tree", str(tree),
                "--size", "1360x900",
            ],
            env=base_env,
            cwd=str(RUN),
            stdout=log_file,
            stderr=subprocess.STDOUT,
        )
        procs.append(proc)
        recorded_pids.add(proc.pid)
        try:
            code = proc.wait(timeout=90)
        except subprocess.TimeoutExpired:
            code = -999
        if code != 0 and log_path.is_file():
            print(log_path.read_text(encoding="utf-8", errors="replace")[-2500:])
        return code, png, tree

    code_md, png_md, tree_md = run_real_headless(
        "real-markdown",
        [
            {"t": 0.0, "type": "tap", "key": "pane-e2e/alpha", "wait_s": 25},
            {"t": 4.5, "type": "move", "x": 6, "y": 6},
        ],
    )
    tt_md = load_texts(tree_md)
    check("real-client markdown answer drawn as document spans", code_md == 0 and any("Live desktop answer" in t for t in tt_md), f"exit={code_md}")
    check("real-client user message drawn", any("Read the sample file and answer" in t for t in tt_md))
    check("command result text drawn after result mark", any("session is now e2e/alpha" in t for t in tt_md))
    prose_wide = False
    if tree_md.is_file():
        data_md = json.loads(tree_md.read_text(encoding="utf-8"))
        for e in data_md.get("elements", []):
            if isinstance(e.get("text"), str) and "Live desktop answer" in e["text"]:
                prose_wide = e["rect"][2] >= 200.0
    check("markdown prose spans full pane width (not narrow column)", prose_wide)

    call_rows = db_query(db, "SELECT call_id FROM tool_calls WHERE name = 'read'")
    call_id = call_rows[0][0] if call_rows else ""
    code_ex, _, tree_ex = run_real_headless(
        "real-expand",
        [
            {"t": 0.0, "type": "tap", "key": f"fold-row-t:{call_id}", "wait_s": 25},
            {"t": 0.5, "type": "tap", "key": f"fold-row-c:{call_id}", "wait_s": 10},
            {"t": 2.5, "type": "move", "x": 6, "y": 6},
        ],
    )
    tt_ex = load_texts(tree_ex)
    check(
        "expanded real tool result body and head fields drawn",
        code_ex == 0 and any("DESKTOP_LIVE_READ_MARKER_42" in t for t in tt_ex) and any("sample.txt" in t for t in tt_ex),
        f"exit={code_ex}",
    )

    code_sp, _, tree_sp = run_real_headless(
        "real-split",
        [
            {"t": 0.0, "type": "tap", "key": "pane-e2e/alpha", "wait_s": 25},
            {"t": 0.8, "hold": "ctrl"},
            {"t": 1.0, "type": "tap", "key": "session-e2e/beta"},
            {"t": 1.3, "hold": ""},
            {"t": 3.5, "type": "move", "x": 6, "y": 6},
        ],
    )
    pa = element_by_key(tree_sp, "pane-e2e/alpha")
    pb = element_by_key(tree_sp, "pane-e2e/beta")
    split_ok = code_sp == 0 and pa is not None and pb is not None and pb["rect"][0] >= pa["rect"][0] + pa["rect"][2] - 2
    check("Ctrl+Click added second session pane in horizontal split", split_ok, f"pa={pa and pa['rect']} pb={pb and pb['rect']}")

    long_cmd = '/set_session{"id":"e2e/from_window","config":{"model_config":{"model":"fake/flash-fake"}}}'
    code_cmd, _, _ = run_real_headless(
        "real-command",
        [
            {"t": 0.0, "type": "tap", "key": "composer", "wait_s": 10},
            {"t": 0.3, "type": "type", "text": long_cmd, "every": 0.01},
            {"t": 2.5, "type": "key", "name": "Enter"},
            {"t": 5.5, "type": "move", "x": 6, "y": 6},
        ],
    )
    rows = db_query(db, "SELECT name, model FROM sessions WHERE name = 'e2e/from_window'")
    check("typed /set_session in desktop composer created real SQLite session row", code_cmd == 0 and len(rows) == 1 and rows[0][1] == "fake/flash-fake", f"exit={code_cmd} rows={rows}")

    # Keep evidence images for the reader before deleting the run's homes.
    KEEP.mkdir(parents=True, exist_ok=True)
    for name in ("live-transcript.png", "real-markdown.png", "real-expand.png", "real-split.png"):
        src = RUN / name
        if src.is_file():
            shutil.copy2(src, KEEP / name)

    passed = sum(1 for (_, ok, _) in checks if ok)
    failed = len(checks) - passed
    elapsed = time.monotonic() - STARTED
    VERIFY_DIR.mkdir(parents=True, exist_ok=True)
    record = {
        "area": "desktop-live",
        "sha": SHA,
        "build": f"build {SHA}",
        "commands": [
            "cargo build -p gongga-server -p gongga-client -p gongga-desktop",
            "bash scripts/desktop_live_selftest.sh",
        ],
        "observations": {
            "server_lock_pid": server_lock_pid,
            "fake_llm_pid": fake_proc.pid if fake_proc else None,
            "desktop_client_pids": child_pids,
            "sqlite_db": "worktree .dev temporary gongga.db (deleted after run)",
            "live_screenshot": ".dev/desktop-live/last/live-transcript.png",
            "real_tree_screenshot": ".dev/desktop-live/last/real-markdown.png",
        },
        "scenarios": [
            {"name": n, "result": "pass" if ok else "fail", "detail": d} for (n, ok, d) in checks
        ],
        "invalidates": ["crates/desktop/src", "crates/client/src", "crates/server/src", "Rune pin"],
    }
    (VERIFY_DIR / f"{SHA.split('-')[0]}-desktop-live.json").write_text(
        json.dumps(record, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    if failed == 0:
        print(f"PASS · desktop live selftest · {elapsed:.1f}s · build {SHA} · {passed} checks")
        return 0
    print(f"FAIL · desktop live selftest · {failed} check(s) failed · {elapsed:.1f}s · build {SHA}")
    print(f"temporary run directory: {RUN}")
    return 1


def cleanup() -> None:
    # Kill only exact recorded processes owned by this test, then remove our temp home.
    for proc in procs:
        if proc.poll() is None:
            subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"], capture_output=True)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
    if server_lock_pid:
        kill_pid_exact(server_lock_pid)
    if fake_proc is not None and fake_proc.poll() is None:
        fake_proc.kill()
        try:
            fake_proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
    if server_lock_pid and pid_alive(server_lock_pid):
        kill_pid_exact(server_lock_pid)
    deadline = time.time() + 10
    while time.time() < deadline:
        try:
            shutil.rmtree(RUN)
            break
        except FileNotFoundError:
            break
        except OSError:
            time.sleep(0.5)
    if RUN.exists() and failed_count() == 0:
        print(f"note: temporary home still present: {RUN}", flush=True)


def failed_count() -> int:
    return sum(1 for (_, ok, _) in checks if not ok)


if __name__ == "__main__":
    try:
        code = main()
        cleanup()
        sys.exit(code)
    except Exception as exc:
        slog = RUN / "server.log"
        if slog.is_file():
            print(slog.read_text(encoding="utf-8", errors="replace")[-2000:])
        cleanup()
        print(f"FAIL · desktop live selftest · exception {exc!r}")
        sys.exit(1)
