#!/usr/bin/env python3
"""Exercise PTC on one owned server, then cancel it and remove its home."""

import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "ship/skills/gongga"))
import gongga  # noqa: E402


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def wait_file(path):
    while not path.is_file() or not path.read_text(encoding="utf-8").strip():
        time.sleep(0.05)
    return path.read_text(encoding="utf-8").strip()


def command(arguments, environment):
    result = subprocess.run(arguments, cwd=ROOT, env=environment, text=True, capture_output=True, check=False)
    print(f"$ {' '.join(map(str, arguments))}\n{result.stdout}{result.stderr}exit={result.returncode}", flush=True)
    return result


def owned_server(pid, home):
    """Print the exact pid/home match; never use a broad process matcher."""
    if os.name != "nt":
        cmdline = Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
        return str(home) in cmdline
    home_forms = {str(home), home.as_posix(), str(home).replace("\\", "/")}
    quoted = ", ".join("'" + form.replace("'", "''") + "'" for form in home_forms)
    script = (
        f"$p = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; "
        f"if (-not $p -or $p.Name -ne 'gongga-server.exe') {{ exit 1 }}; "
        f"$forms = @({quoted}); "
        "$match = $false; foreach ($form in $forms) { if ($p.CommandLine.Contains($form)) { $match = $true } }; "
        "if (-not $match) { exit 1 }; Write-Output $p.ProcessId"
    )
    result = subprocess.run(["powershell", "-NoProfile", "-Command", script], text=True, capture_output=True, check=False)
    print(f"cleanup dry-pass pid={pid} home={home}: {result.stdout.strip() or 'no exact match'}", flush=True)
    return result.returncode == 0 and result.stdout.strip() == str(pid)


def watchdog_pid(pid, home):
    """Print the lock process's exact-home parent before any cleanup kill."""
    if os.name != "nt":
        return None
    forms = {str(home), home.as_posix(), str(home).replace("\\", "/")}
    quoted = ", ".join("'" + form.replace("'", "''") + "'" for form in forms)
    script = (
        f"$p = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; "
        f"if (-not $p -or $p.Name -ne 'gongga-server.exe') {{ exit 1 }}; "
        f"$forms = @({quoted}); $owned = $false; foreach ($form in $forms) {{ if ($p.CommandLine.Contains($form)) {{ $owned = $true }} }}; "
        "if (-not $owned) { exit 1 }; $w = Get-CimInstance Win32_Process -Filter \"ProcessId=$($p.ParentProcessId)\"; "
        f"if (-not $w -or $w.Name -ne 'gongga-server.exe') {{ exit 1 }}; $parentOwned = $false; "
        "foreach ($form in $forms) { if ($w.CommandLine.Contains($form)) { $parentOwned = $true } }; "
        "if (-not $parentOwned) { exit 1 }; Write-Output $w.ProcessId"
    )
    result = subprocess.run(["powershell", "-NoProfile", "-Command", script], text=True, capture_output=True, check=False)
    value = result.stdout.strip()
    print(f"cleanup watchdog dry-pass child={pid} parent={value or 'none'} home={home}", flush=True)
    return int(value) if result.returncode == 0 and value.isdigit() else None


def main():
    started = time.monotonic()
    build = command(["git", "rev-parse", "HEAD"], os.environ.copy()).stdout.strip()
    work = Path(tempfile.mkdtemp(prefix=f"ptc-{os.getpid()}-", dir=ROOT / ".dev"))
    home = work / "home"
    agents = work / "agents"
    private = work / "private"
    fixture = agents / "skills/fixture_ptc"
    bare = agents / "skills/bare_ptc"
    fixture.mkdir(parents=True)
    bare.mkdir(parents=True)
    (fixture / "__init__.py").write_text("def answer():\n    return 42\n", encoding="utf-8")
    (fixture / "pyproject.toml").write_text(
        '[project]\nname = "gongga-fixture-ptc"\nversion = "0.1.0"\nrequires-python = ">=3.9"\n',
        encoding="utf-8",
    )
    (bare / "__init__.py").write_text("def answer():\n    return 43\n", encoding="utf-8")
    for skill in (fixture, bare):
        (skill / "SKILL.md").write_text("---\nname: " + skill.name + "\ndescription: PTC probe fixture.\n---\n", encoding="utf-8")
    roster = work / "providers.toml"
    roster.write_text(
        '[[provider]]\nid = "fake"\nname = "Fake"\nkey_env = "PTC_SELFTEST_KEY"\n'
        '[[provider.endpoint]]\nid = "openai"\napi = "openai-responses"\nbase_url = "http://127.0.0.1:1/v1"\n'
        '[[provider.model]]\nid = "fake"\nname = "Fake"\ntier = "flash"\ncontext = 100000\nmodalities = ["text"]\n'
        'price = { input = 0, cache_read = 0, output = 0 }\n',
        encoding="utf-8",
    )
    home.mkdir()
    content = work / "content.git"
    command(["git", "clone", "--bare", str(ROOT / "ship"), str(content)], os.environ.copy())
    ship_head = command(["git", "-C", str(ROOT / "ship"), "rev-parse", "HEAD"], os.environ.copy()).stdout.strip()
    command(["git", "-C", str(content), "branch", "-f", "main", ship_head], os.environ.copy())
    port = free_port()
    scrub = (
        "GONGGA_MODEL", "GONGGA_PROVIDER", "GONGGA_BASE_URL", "GONGGA_API_KEY", "GONGGA_API_KEY_ENV",
        "GONGGA_HTTP", "GONGGA_SERVER", "GONGGA_BIND", "GONGGA_SESSION", "GONGGA_CLI",
        "GONGGA_REMOTE", "GONGGA_REMOTE_CWD",
    )
    environment = {key: value for key, value in os.environ.items() if key not in scrub}
    environment.update({
        "GONGGA_HOME": str(home),
        "GONGGA_KEY": f"ptc-selftest-{os.getpid()}",
        "GONGGA_SHIP_URL": str(content),
        "GONGGA_AGENTS_DIR": str(agents),
        "GONGGA_AGENTS_HOME": str(private),
        "GONGGA_PROVIDERS_CATALOG": str(roster),
        "PTC_SELFTEST_KEY": "sk-fake",
    })
    server = ROOT / "target/debug/gongga-server.exe"
    if not server.is_file():
        server = ROOT / "target/debug/gongga-server"
    log = work / "server.log"
    with log.open("w", encoding="utf-8") as output:
        process = subprocess.Popen(
            [str(server), "--home", str(home), "--bind", f"127.0.0.1:{port}", "--log", "info"],
            cwd=ROOT,
            env=environment,
            stdout=output,
            stderr=subprocess.STDOUT,
        )
    client = None
    succeeded = False
    try:
        pid = int(wait_file(home / "server.lock"))
        endpoint = wait_file(home / "server.http")
        print(f"server.lock pid={pid}; server.http={endpoint}", flush=True)
        client = gongga.connect(endpoint=endpoint, key=environment["GONGGA_KEY"], home=str(home), timeout=120.0)
        client.new_session(id="probe", config={"model_config": {"model": "fake/fake"}, "workspace": {"cwd": str(ROOT)}}).raise_for_status()
        direct = client.call(
            "exec", session="probe", bin="gongga-ptc.cmd", id="probe/direct",
            input=json.dumps({"code": "print('direct-channel')"}), wait=15000,
        )
        print(f"direct channel: ok={direct.ok} message={direct.message}", flush=True)
        assert direct.ok and "direct-channel" in direct.message

        def cell(code, wait=60000, channel="probe/kernel"):
            if client is None:
                raise RuntimeError("the PTC client is not connected")
            reply = client.call("run_code", session="probe", id=channel, code=code, wait=wait)
            print(f"cell {code!r}: ok={reply.ok} message={reply.message}", flush=True)
            if not reply.ok:
                raise AssertionError(reply.message)
            lines = [line for line in reply.message.splitlines() if line.startswith("{")]
            if not lines:
                raise AssertionError(f"no JSON result in {reply.message!r}")
            answer = json.loads(lines[-1])
            if "output" in answer and "result" not in answer:
                nested = [line for line in answer["output"].splitlines() if line.startswith("{")]
                if not nested:
                    raise AssertionError(f"no cell JSON in {answer['output']!r}")
                answer = json.loads(nested[-1])
            return answer

        answer = cell("value = 6 * 7\nvalue")
        assert answer["result"] == "42" and answer["error"] is None
        answer = cell("import asyncio\nawait asyncio.sleep(0)\nprint(value)\nvalue")
        assert answer["stdout"] == "42\n" and answer["result"] == "42"
        answer = cell("import fixture_ptc\nfixture_ptc.answer()")
        assert answer["result"] == "42" and "fixture_ptc" not in answer["unavailable"]
        answer = cell("import bare_ptc\nbare_ptc.answer()")
        assert answer["result"] == "43" and "bare_ptc" not in answer["unavailable"]
        answer = cell("import gongga\ngongga.connect().set_state(namespace='ptc', key='ptc-probe', value='stored')\ngongga.connect().get_state(namespace='ptc', key='ptc-probe')")
        assert answer["error"] is None and "session probe" in answer["result"] and "ptc-probe" in answer["result"]
        answer = cell("1 / 0")
        assert answer["error"]["name"] == "ZeroDivisionError" and "ptc-cell" in answer["error"]["traceback"]
        answer = cell("value + 1")
        assert answer["result"] == "43"

        selection = home / ".ptc-environment.json"
        first = json.loads(selection.read_text(encoding="utf-8"))["environment"]
        project = fixture / "pyproject.toml"
        project.write_text(project.read_text(encoding="utf-8") + 'description = "second generation"\n', encoding="utf-8")
        answer = cell("import fixture_ptc\nfixture_ptc.answer()", channel="probe/second")
        second = json.loads(selection.read_text(encoding="utf-8"))["environment"]
        assert answer["result"] == "42" and first != second and Path(first).is_dir()
        answer = cell("value + 2")
        assert answer["result"] == "44"
        print(f"generations: live={first}; replacement={second}; old remains={Path(first).is_dir()}", flush=True)
        cut = client.call("run_code", session="probe", id="probe/kernel", code="import time\ntime.sleep(2)\n'finished'", wait=50)
        print(f"wait-cut: ok={cut.ok} message={cut.message}", flush=True)
        assert cut.ok
        read = client.call("exec", session="probe", id="probe/kernel", wait=10000)
        print(f"wait-cut read: ok={read.ok} message={read.message}", flush=True)
        assert read.ok and "finished" in read.message
        client.close()
        client = None
        print("PASS", flush=True)
        succeeded = True
        return 0
    except BaseException as error:
        print(f"FAIL {type(error).__name__}: {error}", flush=True)
        if log.is_file():
            print(log.read_text(encoding="utf-8", errors="replace")[-12000:], flush=True)
        return 1
    finally:
        if client is not None:
            client.close()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            lock = home / "server.lock"
            if lock.is_file():
                pid = int(lock.read_text(encoding="utf-8").strip())
                child_owned = owned_server(pid, home)
                parent = watchdog_pid(pid, home)
                if parent is not None:
                    command(["taskkill", "/PID", str(parent), "/F"] if os.name == "nt" else ["kill", str(parent)], environment)
                if child_owned and owned_server(pid, home):
                    command(["taskkill", "/PID", str(pid), "/F"] if os.name == "nt" else ["kill", str(pid)], environment)
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    pass
                if not owned_server(pid, home):
                    lock.unlink(missing_ok=True)
        if (home / "server.lock").exists():
            print(f"FAIL server.lock remains; leaving {work} for inspection", flush=True)
        else:
            def remove_readonly(function, path, _error):
                os.chmod(path, 0o700)
                function(path)
            shutil.rmtree(work, onexc=remove_readonly)
            print(f"removed {work}", flush=True)
        print(f"{'PASS' if succeeded else 'FAIL'} · {time.monotonic() - started:.2f}s · build {build}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
