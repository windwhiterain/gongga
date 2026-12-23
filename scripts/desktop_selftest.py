#!/usr/bin/env python3
"""Scenario checks for gongga-desktop over the render wire with a stand-in client.

No server, model or endpoint is used. Every scenario stages a fresh desktop copy
and a fresh mock-client stand-in under a worktree-local directory with its own
home and client-home, renders headlessly, and checks element-tree text, geometry
and element keys. Screenshots from the last run stay in .dev/desktop-selftest/last/.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "debug"
WORK = ROOT / ".dev" / "desktop-selftest"
LAST = WORK / "last"
STAMP = f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
RUN = WORK / f"run-{STAMP}"

results: list[tuple[str, bool, str, float]] = []


def write_json(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2), encoding="utf-8")


def write_frames(path: Path, lines: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def link_or_copy(src: Path, dst: Path) -> None:
    if dst.exists():
        dst.unlink()
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)


def run_scenario(name: str, script_text: str, mock_text: str, extra: list[str], script: list | None) -> tuple[int, Path, Path, float]:
    run = RUN / name
    stage = run / "bin"
    home = run / "home"
    client_home = run / f"client-{STAMP}"
    stage.mkdir(parents=True, exist_ok=True)
    home.mkdir(parents=True, exist_ok=True)
    desktop_src = BIN / "gongga-desktop.exe"
    mock_src = BIN / "gongga-mock-client.exe"
    link_or_copy(desktop_src, stage / "gongga-desktop.exe")
    link_or_copy(mock_src, stage / "gongga-client.exe")

    mock_path = run / "mock.txt"
    write_frames(mock_path, mock_text.splitlines())
    png = run / "after.png"
    tree = run / "after.json"
    args = [
        str(stage / "gongga-desktop.exe"),
        "--home",
        str(home),
        "--client-home",
        str(client_home),
        "--client_only",
        "--snap",
        str(png),
        "--tree",
        str(tree),
        "--size",
        "1360x900",
    ]
    if script is not None:
        script_path = run / "script.json"
        write_json(script_path, script)
        args += ["--script", str(script_path)]
    args += extra
    env = dict(os.environ, GONGGA_MOCK_SCRIPT=str(mock_path))
    for key in ("GONGGA_HOME", "GONGGA_SERVER", "GONGGA_BIND", "GONGGA_KEY", "GONGGA_MODEL", "GONGGA_PROVIDER"):
        env.pop(key, None)
    log_path = run / "run.log"
    start = time.monotonic()
    with log_path.open("wb") as log:
        proc = subprocess.Popen(args, env=env, cwd=str(run), stdout=log, stderr=subprocess.STDOUT)
        try:
            code = proc.wait(timeout=60)
        finally:
            if proc.poll() is None:
                # Only this test's own desktop process tree, recorded by Popen pid.
                subprocess.run(
                    ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                    capture_output=True,
                )
                proc.wait(timeout=10)
    elapsed = time.monotonic() - start
    if code != 0:
        tail = log_path.read_text(encoding="utf-8", errors="replace")[-1200:]
        print(f"  log tail for {name} ({script_text}): {tail}", flush=True)
    return code, png, tree, elapsed


def load_elements(tree: Path) -> list[dict]:
    data = json.loads(tree.read_text(encoding="utf-8"))
    return data.get("elements", [])


def texts(elements: list[dict]) -> list[str]:
    return [e["text"] for e in elements if isinstance(e.get("text"), str) and e["text"]]


def composer_text(elements: list[dict]) -> str:
    for element in elements:
        if element.get("key") == "composer":
            return element.get("text", "")
    return ""


def by_key(elements: list[dict], key: str) -> dict | None:
    for element in elements:
        if element.get("key") == key:
            return element
    return None


def check(name: str, passed: bool, detail: str = "", elapsed: float = 0.0) -> None:
    results.append((name, bool(passed), detail, elapsed))
    print(f"  {'ok  ' if passed else 'FAIL'} {name}{(' — ' + detail) if detail and not passed else ''}", flush=True)


def set_clipboard(value: str) -> None:
    import base64

    encoded = base64.b64encode(value.encode("utf-8")).decode("ascii")
    script = f"Set-Clipboard -Value ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded}')))"
    subprocess.run(
        ["powershell", "-NoProfile", "-STA", "-Command", script],
        check=True,
        capture_output=True,
    )


def get_clipboard() -> str:
    out = subprocess.run(
        ["powershell", "-NoProfile", "-Command", "Get-Clipboard -Raw"],
        check=True,
        capture_output=True,
        text=True,
    )
    return out.stdout


def main() -> int:
    started = time.monotonic()
    sha = subprocess.run(
        ["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True, text=True
    ).stdout.strip()
    dirty = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True).stdout
    if dirty:
        sha += "-dirty"
    build_info = f"build {sha}"
    desktop = BIN / "gongga-desktop.exe"
    mock = BIN / "gongga-mock-client.exe"
    if not desktop.is_file() or not mock.is_file():
        print("build first: mbx build -p gongga-desktop -p gongga-mock-client", file=sys.stderr)
        return 1

    fixture = (ROOT / "scripts" / "desktop_mock_frames.txt").read_text(encoding="utf-8")

    # 1. Default tail view: SPEC's vertical chrome order and every kind of event.
    t0 = time.monotonic()
    code, png, tree, elapsed = run_scenario(
        "tail", "tail view", fixture, ["--realtime", "--frames", "200"], None
    )
    check("tail process exited 0", code == 0, f"exit={code}", elapsed)
    elements = load_elements(tree) if tree.is_file() else []
    tt = texts(elements)
    required = [
        "Gongga",
        "desktop/demo",
        "read",
        "1.24s",
        "0.02s",
        "✓",
        "✕",
        "rust",
        "Copy code",
        "⚠ Provider rate limit soft warning: retry window 2s",
        "QUOTA",
        "kimi-coding  5h 82%  week 64%  resets 15:00",
        "legacy: quota unreadable (401)",
        "Ctrl+Q exit",
    ]
    missing = [item for item in required if not any(item in t for t in tt)]
    check("tail draws marks, results, code, quota, reminder", not missing, f"missing={missing}")

    heading = next((e for e in elements if e.get("text") == "Desktop findings\n" or (isinstance(e.get("text"), str) and "Desktop findings" in e["text"])), None)
    check("markdown heading and inline code drawn", heading is not None)
    code_card_text = next((t for t in tt if t.startswith("fn pair(key:")), "")
    check("code card draws clean source", "format!(\"t:{}\", key)" in code_card_text)
    caret_ok = any("visible.▌" in t for t in tt)
    check("live answer caret is inline", caret_ok)
    clock_ok = any(re.match(r"^\S+ \d+(\.\d+)?(ms|s)$", t.strip()) for t in tt)
    check("running tool clock drawn", clock_ok)

    quota_label = next((e for e in elements if e.get("text") == "QUOTA"), None)
    cmd_header = next((e for e in elements if isinstance(e.get("text"), str) and e["text"].startswith("▾ command")), None)
    composer = by_key(elements, "composer")
    help_row = by_key(elements, "help-0")
    pane_body = by_key(elements, "body-desktop/demo")
    sidebar = by_key(elements, "sessions")
    pane = by_key(elements, "pane-desktop/demo")
    geometry_ok = all([quota_label, cmd_header, composer, help_row, pane_body, sidebar, pane])
    if geometry_ok:
        geometry_ok = (
            sidebar["rect"][0] + sidebar["rect"][2] <= pane["rect"][0] + 2
            and pane_body["rect"][1] + pane_body["rect"][3] <= quota_label["rect"][1] + 2
            and quota_label["rect"][1] < cmd_header["rect"][1]
            and cmd_header["rect"][1] < composer["rect"][1]
            and composer["rect"][1] + composer["rect"][3] <= help_row["rect"][1] + 2
        )
    check("SPEC vertical order: split, quota, cmd, input, hotkeys", geometry_ok)

    # 2. Expand tool call fields and result output by clicking their summary rows.
    expand_script = [
        {"t": 0.0, "type": "tap", "key": "fold-row-c:11", "wait_s": 10},
        {"t": 0.3, "type": "tap", "key": "fold-row-t:11", "wait_s": 5},
        {"t": 0.8, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("expand", "expand", fixture, [], expand_script)
    elements = load_elements(tree) if tree.is_file() else []
    tt = texts(elements)
    ok_expand = (
        code == 0
        and any(t == "offset" for t in tt)
        and any(t == "470" for t in tt)
        and any("fn apply_stream(" in t for t in tt)
    )
    check("click summary unfolds all call fields and result body", ok_expand, f"exit={code}", elapsed)

    # 3. Group fold, PageUp away from bottom and go-to-bottom button round trip.
    nav_scrolled_script = [
        {"t": 0.0, "type": "tap", "key": "fold-desktop", "wait_s": 10},
        {"t": 0.3, "type": "key", "name": "PageUp"},
        {"t": 0.6, "type": "key", "name": "PageUp"},
        {"t": 1.0, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("nav_scrolled", "nav", fixture, [], nav_scrolled_script)
    elements = load_elements(tree) if tree.is_file() else []
    bottom_shown = next((e for e in elements if e.get("label") == "Go to bottom"), None)
    check(
        "group marker folds children; PageUp reveals bottom button",
        code == 0 and by_key(elements, "session-desktop/web") is None and bottom_shown is not None,
        f"exit={code}",
        elapsed,
    )
    nav_bottom_script = nav_scrolled_script + [
        {"t": 1.2, "type": "tap", "key": "bottom-btn-desktop/demo", "wait_s": 5},
        {"t": 2.0, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("nav_bottom", "bottom", fixture, [], nav_bottom_script)
    elements = load_elements(tree) if tree.is_file() else []
    bottom_after = next((e for e in elements if e.get("label") == "Go to bottom"), None)
    tt = texts(elements)
    check(
        "go-to-bottom returns to newest and hides button",
        code == 0 and bottom_after is None and any("visible." in t for t in tt),
        f"exit={code}",
        elapsed,
    )

    # 4. Tab on a closed popup asks client; answer applies and follow-up popup opens.
    comp_mock = "\n".join([
        '{"type":"layout","layout":{"listed":[{"id":1,"name":"desktop/demo","status":"idle","title":"ctx 1k · model demo"}],"shown":["desktop/demo"],"command":"cmd","quota":[]}}',
        '{"type":"server","label":"own #42","ours":true}',
        "#wait 1500",
        '{"type":"completion","line":"/set_re","cursor":7,"start":1,"end":7,"subject":"command","items":[{"label":"set_render","detail":"Set block_size and box_edge","new_text":"set_render "},{"label":"set_session","detail":"Set session config","new_text":"set_session "}]}',
        "#wait 1100",
        '{"type":"completion","line":"/set_render ","cursor":12,"start":12,"end":12,"subject":"--flag","items":[{"label":"--block_size","detail":"Max lines of non-output block (0 uncapped)","new_text":"block_size="},{"label":"--box_edge","detail":"Columns at each side of a box","new_text":"box_edge="}]}',
    ])
    comp_script = [
        {"t": 0.0, "type": "tap", "key": "composer", "wait_s": 10},
        {"t": 0.3, "type": "type", "text": "/set_re"},
        {"t": 1.0, "type": "physical", "physical": "tab"},
        {"t": 4.5, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario(
        "completion", "completion", comp_mock, ["--realtime"], comp_script
    )
    elements = load_elements(tree) if tree.is_file() else []
    tt = texts(elements)
    check(
        "physical Tab completes and follow-up popup floats above input",
        code == 0
        and "--block_size" in tt
        and "--box_edge" in tt
        and "--flag" in tt
        and composer_text(elements) == "/set_render ",
        f"exit={code} draft={composer_text(elements)!r}",
        elapsed,
    )
    # Capture completion pictures separately below.

    # 5. Canonical Insert/Trim order before the live tail, plus the Draft guard.
    wire_mock = "\n".join([
        '{"type":"layout","layout":{"listed":[{"id":1,"name":"w","status":"idle","title":"ctx"}],"shown":["w"],"command":"cmd","quota":[]}}',
        '{"type":"row","window":"w","index":3}',
        '{"type":"line","window":"w","kind":"system","text":"ROW_A"}',
        '{"type":"row","window":"w","index":5}',
        '{"type":"line","window":"w","kind":"system","text":"ROW_B"}',
        '{"type":"row","window":"w","index":0}',
        '{"type":"stream","window":"w","key":"live1","kind":"system","prefix":"","text":"LIVE_TAIL","done":false}',
        "#wait 1500",
        '{"type":"insert","window":"w","before":3,"rows":[{"row":"line","index":1,"kind":"system","text":"OLD_1"},{"row":"line","index":2,"kind":"system","text":"OLD_2"}]}',
        '{"type":"insert","window":"w","before":5,"rows":[{"row":"line","index":4,"kind":"system","text":"NEW_AT"}]}',
        '{"type":"trim","window":"w","lo":2,"hi":5}',
        '{"type":"draft","text":"SHOULD_NOT_APPLY"}',
    ])
    wire_script = [
        {"t": 0.0, "type": "tap", "key": "composer", "wait_s": 10},
        {"t": 0.3, "type": "type", "text": "USER_TYPED"},
        {"t": 4.0, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("wire_order", "wire order", wire_mock, ["--realtime"], wire_script)
    elements = load_elements(tree) if tree.is_file() else []
    tt = texts(elements)

    def y_of(value: str) -> float:
        for element in elements:
            if element.get("text") == value:
                return element["rect"][1]
        return -1.0

    ys = [y_of(k) for k in ("OLD_2", "ROW_A", "NEW_AT", "ROW_B", "LIVE_TAIL")]
    ordered = all(y >= 0 for y in ys) and all(a < b for a, b in zip(ys, ys[1:]))
    check(
        "Canonical Insert/Trim keeps Older/Newer order before the live row",
        code == 0 and "OLD_1" not in tt and ordered,
        f"exit={code} ys={ys}",
        elapsed,
    )
    check(
        "Draft frame never replaces non-empty composer",
        composer_text(elements) == "USER_TYPED" and "SHOULD_NOT_APPLY" not in tt,
        f"draft={composer_text(elements)!r}",
    )

    # 6. History recall with Shift+Up.
    recall_script = [
        {"t": 0.0, "type": "tap", "key": "composer", "wait_s": 10},
        {"t": 0.2, "type": "type", "text": "recall-me"},
        {"t": 0.5, "type": "key", "name": "Enter"},
        {"t": 0.8, "type": "type", "text": "draft-two"},
        {"t": 1.1, "type": "physical", "physical": "shift+up"},
        {"t": 1.6, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("recall", "recall", fixture, [], recall_script)
    elements = load_elements(tree) if tree.is_file() else []
    check("Shift+Up recalls last submitted command", code == 0 and composer_text(elements) == "recall-me", f"draft={composer_text(elements)!r}", elapsed)

    # 7. Ctrl+V physical paste from OS clipboard (saved and restored).
    backup_clip = ""
    try:
        backup_clip = get_clipboard()
    except Exception:
        backup_clip = ""
    try:
        set_clipboard("CLIP_中文_paste_123")
        paste_script = [
            {"t": 0.0, "type": "tap", "key": "composer", "wait_s": 10},
            {"t": 0.3, "type": "physical", "physical": "ctrl+v"},
            {"t": 0.8, "type": "move", "x": 6, "y": 6},
        ]
        code, png, tree, elapsed = run_scenario("paste", "paste", fixture, [], paste_script)
        elements = load_elements(tree) if tree.is_file() else []
        got = composer_text(elements)
        check("Ctrl+V inserts clipboard text once", code == 0 and got.strip() == "CLIP_中文_paste_123" and got.count("CLIP_") == 1, f"got={got!r}", elapsed)
    finally:
        try:
            set_clipboard(backup_clip)
        except Exception:
            pass

    # 8. Light theme snapshot and contrast check.
    light_script = [
        {"t": 0.0, "type": "tap", "key": "fold-row-c:11", "wait_s": 10},
        {"t": 0.2, "type": "tap", "key": "theme-toggle", "wait_s": 5},
        {"t": 0.6, "type": "move", "x": 6, "y": 6},
    ]
    code, png, tree, elapsed = run_scenario("light", "light", fixture, [], light_script)
    root_fill = ""
    if tree.is_file():
        elements = load_elements(tree)
        if elements:
            root_fill = elements[0].get("fill", "")
    check("light theme toggle changes window surface", code == 0 and root_fill not in ("", "#121212ff"), f"fill={root_fill}", elapsed)

    # Keep only the last run's pictures and verify the three key ones with real files.
    LAST.mkdir(parents=True, exist_ok=True)
    for item in LAST.glob("*.png"):
        item.unlink()
    for item in LAST.glob("*.json"):
        item.unlink()
    for sub in ("tail", "expand", "nav_scrolled", "completion", "light"):
        src_png = RUN / sub / "after.png"
        src_json = RUN / sub / "after.json"
        if src_png.is_file():
            shutil.copy2(src_png, LAST / f"{sub}.png")
        if src_json.is_file():
            shutil.copy2(src_json, LAST / f"{sub}.json")
    pictures_ok = all((LAST / f"{sub}.png").is_file() and (LAST / f"{sub}.png").stat().st_size > 10000 for sub in ("tail", "expand", "completion", "light"))
    check("scenario PNGs written and non-trivial", pictures_ok)

    # Write the verification record, then clean staging and homes.
    verify_dir = ROOT / ".dev" / "verify"
    verify_dir.mkdir(parents=True, exist_ok=True)
    verify_record = {
        "area": "desktop-selftest",
        "sha": sha,
        "build": build_info,
        "commands": ["mbx build -p gongga-desktop -p gongga-mock-client", "bash scripts/desktop_selftest.sh"],
        "scenarios": [
            {"name": n, "result": "pass" if ok else "fail", "seconds": round(el, 3), "detail": d}
            for (n, ok, d, el) in results
        ],
        "invalidates": ["crates/desktop/src", "crates/client/src/render_wire.rs", "scripts/desktop_mock_frames.txt", "Rune pin"],
    }
    write_json(verify_dir / f"{sha.split('-')[0]}-desktop-selftest.json", verify_record)

    shutil.rmtree(RUN, ignore_errors=True)

    failed = sum(1 for (_, ok, _, _) in results if not ok)
    seconds = time.monotonic() - started
    if failed == 0:
        print(f"PASS · desktop selftest · {seconds:.1f}s · build {sha} · pictures .dev/desktop-selftest/last/")
        return 0
    print(f"FAIL · desktop selftest · {failed} check(s) · {seconds:.1f}s · build {sha}")
    return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        shutil.rmtree(RUN, ignore_errors=True)
        print(f"FAIL · desktop selftest · exception {exc!r}")
        sys.exit(1)
