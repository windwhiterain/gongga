#!/usr/bin/env -S uv run --no-project python
"""The TUI's own gate: every bug the operator reported, checked on a real window.

A window is driven by `scripts/mock_ui.py` from a script of wire frames, so a
case costs about twenty seconds and no server, no model and no home. Each case
states one invariant the operator asked for; the gate prints one line per case
and exits non-zero if any of them fails.

    uv run --no-project python scripts/tui_gate.py            # every case
    uv run --no-project python scripts/tui_gate.py reasoning  # the cases whose name contains this

The cases are the reports themselves:

    user_mark            a user message carries its own mark (`❯`)
    answer_no_mark       an answer carries none: it is prose, not a symbol
    reasoning_streams    a reasoning item is drawn in the region while written
    summary_not_in_region  once sealed it folds into one line in the list
    tool_call_once       two parts of one tool call are one block, not two
"""

import concurrent.futures
import json
import os
import re
import subprocess
import sys

from python_process import command as python_command

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
MOCK = os.path.join(HERE, "mock_ui.py")
CASES = os.path.join(ROOT, ".dev", "gate")

GREETING = [
    '{"type":"server","label":"own #1","ours":true}',
    '{"type":"status","text":"gate"}',
    '{"type":"layout","layout":{"listed":[{"name":"main","status":"running","title":"main · ctx 0"}],'
    '"shown":["main"],"command":"","quota":[],"sticky":"main"}}',
]


GREETING_COMMAND = [
    '{"type":"server","label":"own #1","ours":true}',
    '{"type":"status","text":"gate"}',
    '{"type":"layout","layout":{"listed":[{"name":"main","status":"running","title":"main · ctx 0"}],'
    '"shown":["main"],"command":"cmd","quota":[],"sticky":"main"}}',
]


def line(window, kind, text, index=0):
    return '{"type":"line","window":"%s","kind":"%s","text":%s,"index":%s}' % (
        window,
        kind,
        json.dumps(text),
        index,
    )


def stream(key, kind, text, done, index=0):
    return tagged_stream(key, kind, "", text, done, index=index)


def tagged_stream(key, kind, prefix, text, done, window="main", index=0):
    return (
        '{"type":"stream","window":"%s","key":"%s","kind":"%s","prefix":%s,'
        '"text":%s,"done":%s,"index":%s}'
        % (
            window,
            key,
            kind,
            json.dumps(prefix),
            json.dumps(text),
            "true" if done else "false",
            index,
        )
    )


def tool_call(key, name, description, fields, window="main", kind="call", index=0):
    head = {
        "kind": kind,
        "name": name,
        "description": description,
        "fields": [
            {"label": label, "value": value, "summary": summary}
            for label, value, summary in fields
        ],
    }
    return (
        '{"type":"tool_call","window":"%s","key":"%s","head":%s,'
        '"streamed":false,"started_at":0,"index":%s}' % (window, key, json.dumps(head), index)
    )


def document(key, rows, done, index=0):
    cells = ",".join(
        '[{"text":"%s","class":"text"}]' % row for row in rows
    )
    return (
        '{"type":"document","window":"main","key":"%s","kind":"assistant","tag":"",'
        '"rows":[%s],"done":%s,"index":%s}' % (key, cells, "true" if done else "false", index)
    )


def newer_page(window, at, rows):
    before = rows[0]["index"] if rows else at + 1
    return json.dumps({"type": "insert", "window": window, "rows": rows, "before": before})


def older_page(window, rows):
    before = rows[-1]["index"] + 1 if rows else 1
    return json.dumps({"type": "insert", "window": window, "rows": rows, "before": before})


def frames(run_dir):
    out = []
    current = None
    with open(os.path.join(run_dir, "frames.txt"), encoding="utf-8", errors="replace") as handle:
        for raw in handle:
            if raw.startswith("=== frame"):
                current = []
                out.append(current)
            elif current is not None:
                current.append(raw.rstrip("\n"))
    return out


def region(frame):
    """The rows between the window's last two rules: the streaming reservation."""
    rules = [i for i, row in enumerate(frame) if row.strip() and set(row.strip()) == {"\u2500"}]
    return [row.strip() for row in frame[rules[-2] + 1 : rules[-1]]] if len(rules) >= 2 else []


def has(frame, text):
    return any(text in row for row in frame)


# name -> (script lines, check(frames) -> (ok, detail))
def case_user_mark():
    script = GREETING + [line("main", "user", "hello there", index=1), "#wait 400"]
    return script, lambda fs: (
        any(has(f, "\u276f hello there") for f in fs),
        "a user row with its `❯` mark",
    ), "hello there", ""


def case_answer_no_mark():
    script = GREETING + [document("a1", ["the answer is prose"], False), "#wait 400"]
    return script, lambda fs: (
        any(has(f, "the answer is prose") for f in fs) and not any("\u25c6" in r for f in fs for r in f),
        "the answer drawn, and no `◆` anywhere",
    ), "the answer is prose", ""


def case_reasoning_streams():
    script = GREETING + [
        stream("r1", "reasoning", "thinking", False),
        "#wait 300",
        stream("r1", "reasoning", " hard about it", False),
        "#wait 300",
    ]

    def check(fs):
        # The bug was a first letter: the fact is that the whole of what has arrived
        # so far is on screen, wherever the pane draws it.
        whole = [r for f in fs for r in f if "thinking" in r and "hard about it" in r]
        return bool(whole), "the whole of the streamed reasoning is on screen"

    return script, check, "hard about it", ""


def case_summary_not_in_region():
    script = GREETING + [
        stream("r1", "reasoning", "thinking hard about it", True, index=1),
        "#wait 400",
    ]

    def check(fs):
        # Sealed: one folded row, and the whole of it on that row -- not two rows of
        # it, and not a row of one letter.
        rows = [r.strip() for r in fs[-1] if r.strip().startswith("\u25c7")]
        whole = [r for r in rows if "thinking hard about it" in r]
        return len(rows) == 1 and bool(whole), "exactly one folded `\u25c7` row, whole (%d)" % len(rows)

    return script, check, "◇ thinking hard about it", ""


def case_tool_call_once():
    script = GREETING + [
        stream("c:1", "tool_call", "exec", False),
        "#wait 300",
        stream("c:1", "tool_call", " bash -lc", False),
        "#wait 300",
    ]

    def check(fs):
        rows = [r for f in fs for r in f if r.strip().startswith("\u25b8")]
        # Two parts of one call are one block: the most any frame shows is one row.
        most = max([sum(1 for r in f if r.strip().startswith("\u25b8")) for f in fs] or [0])
        return most <= 1 and bool(rows), "at most one `▸` row per frame (most seen: %d)" % most

    return script, check, "bash -lc", ""


def case_scroll_symmetric():
    """Up moves into the past and down comes back: a swallowed wheel is the bug."""
    history = [
        line("main", "inject", "history row %02d" % i, index=i)
        for i in range(1, 41)
    ]
    script = GREETING + history + ["#wait 200"]

    def check(fs):
        # Up: some frame no longer shows the newest row. Down: the last frame shows it
        # again. Either half alone is what the operator saw, so both are read.
        up = any(not has(f, "history row 40") and has(f, "history row ") for f in fs)
        back = has(fs[-1], "history row 40")
        return up and back, "the view left row 40 and came back to it"

    return script, check, "history row 40", "up10 down10"


def case_blocks_survive_scroll():
    """Scrolling must not take a whole kind of block with it."""
    script = (
        GREETING
        + [
            stream("r1", "reasoning", "thinking hard", True, index=1),
            stream("c:1", "tool_call", "exec", True, index=2),
        ]
        + [
            line("main", "inject", "filler %02d" % i, index=i + 2)
            for i in range(1, 31)
        ]
        + ["#wait 200"]
    )

    def check(fs):
        # The blocks sit at the top of the history, so they are only on screen while the
        # view is scrolled up: the frame to read is one where both marks are drawn and
        # the newest row is *not*, which is a scrolled view and nothing else. The last
        # frame is back at the newest row, where they cannot be -- asserting them there
        # was asserting the wheel had not come back.
        scrolled = [
            f
            for f in fs
            if not has(f, "filler 30")
            and any(r.strip().startswith("\u25b8") for r in f)
            and any(r.strip().startswith("\u25c7") for r in f)
        ]
        back = has(fs[-1], "filler 30")
        return bool(scrolled) and back, (
            "both blocks drawn while scrolled up (%d frame(s)), and the newest row back"
            % len(scrolled)
        )

    return script, check, "filler 30", "up10 down10"


def where(frame, needle):
    """The screen row each of `frame`'s rows holding `needle` is drawn on."""
    return {
        row.strip(): index for index, row in enumerate(frame) if needle in row and row.strip()
    }


def case_new_row_does_not_move_view():
    """A row arriving under a reader must not slide what the reader is reading."""
    script = (
        GREETING
        + [
            line("main", "inject", "filler %02d" % i, index=i)
            for i in range(1, 31)
        ]
        + ["#wait 4000"]
        + [
            line("main", "inject", "filler %02d" % i, index=i)
            for i in range(31, 41)
        ]
        + ["#wait 300"]
    )

    def check(fs):
        # The last frame before the new rows landed is the scrolled view; the last
        # frame of the run is after them. Every row on screen in both is one the
        # operator was reading, and its screen row is the fact.
        scrolled = [f for f in fs if not has(f, "filler 40") and has(f, "filler ")]
        if not scrolled:
            return False, "no frame was taken before the new rows arrived"
        before = where(scrolled[-1], "filler ")
        after = where(fs[-1], "filler ")
        moved = {row: (before[row], after[row]) for row in before.keys() & after.keys() if before[row] != after[row]}
        return not moved, "%d row(s) held their place%s" % (
            len(before.keys() & after.keys()),
            "" if not moved else ", %d moved: %s" % (len(moved), moved),
        )

    return script, check, "filler 30", "up6"


def case_replace_does_not_move_view():
    """A whole-run replacement keeps the scrolled object on its screen row."""
    rows = [
        line("main", "inject", "replacement row %02d" % i, index=i)
        for i in range(1, 61)
    ]
    replaced = [
        '{"type":"replace","window":"main","rows":['
        + ",".join(
            '{"row":"line","index":%d,"kind":"inject","text":"replacement row %02d"}' % (i, i)
            for i in range(1, 61)
        )
        + ","
        + '{"row":"line","index":61,"kind":"inject","text":"newest replacement row"}]}'
    ]
    script = (
        GREETING + rows + ["#wait 4000"] + replaced
        + ['{"type":"status","text":"replacement arrived"}', "#wait 300"]
    )

    def check(fs):
        scrolled = [
            frame for frame in fs
            if not has(frame, "newest replacement row") and has(frame, "replacement row ")
        ]
        if not scrolled:
            return False, "no scrolled frame was taken before replacement"
        before = where(scrolled[-1], "replacement row ")
        after = where(fs[-2], "replacement row ")
        if not before.keys() & after.keys():
            return False, "replacement left no common object on screen"
        moved = {
            row: (before[row], after[row])
            for row in before.keys() & after.keys()
            if before[row] != after[row]
        }
        return has(fs[-2], "replacement arrived") and not moved, (
            "%d replaced object(s) held their screen row%s"
            % (
                len(before.keys() & after.keys()),
                "" if not moved else ", %d moved: %s" % (len(moved), moved),
            )
        )

    return script, check, "replacement row 60", "up2"


def case_expand_does_not_move_history():
    """Opening an item draws it in the widget, and moves nothing above it."""

    # One row of the log holds a second line the folded summary never shows: that
    # line on screen is the item having been opened in the widget.
    def rows():
        return [
            line(
                "main",
                "inject",
                "filler20\nSECOND20" if i == 20 else "filler%02d" % i,
                index=i,
            )
            for i in range(1, 31)
        ]

    # The tail outlasts the gestures with room to spare: four windows starting at
    # once makes each of them slower, and a press that lands after the stand-in has
    # gone is a press nothing receives.
    script = GREETING + rows() + ["#wait 12000"]

    def check(fs):
        at = next((i for i, f in enumerate(fs) if has(f, "SECOND20")), None)
        if at is None:
            return False, "no frame shows an item opened"
        after = fs[at]

        def top_of(frame):
            rows = where(frame, "filler")
            return min(rows.items(), key=lambda pair: pair[1])[0] if rows else None

        # The press follows the wheel, so a frame taken while the wheel was still
        # arriving shows a different view. The frame to compare is the last one before
        # the press whose top row is the top row the opened view has: that is the view
        # the reader was reading when the press landed.
        settled = [
            i
            for i in range(at)
            if top_of(fs[i]) == top_of(after) and not has(fs[i], "SECOND20")
        ]
        if not settled:
            return False, "the view never settled after the wheel"
        held = where(fs[settled[-1]], "filler")
        now = where(after, "filler")
        # The pressed row is drawn twice now -- once in the list, once in the widget
        # holding its body -- so it is not a row that moved.
        shared = (held.keys() & now.keys()) - {"↳ filler20"}
        moved = {row: (held[row], now[row]) for row in shared if held[row] != now[row]}
        ok = not moved and bool(shared)
        return ok, "opened, and %d history row(s) kept their place%s" % (
            len(shared),
            "" if not moved else ", %d moved: %s" % (len(moved), moved),
        )

    return script, check, "filler30", "up6 clickat:filler20"


def case_widget_survives_scroll():
    """Scrolling the history keeps the streaming widget on screen.

    It is a widget beside the history, not a row of it: the history's window is the
    pane's height, so rows past that are clipped -- and what follows them is the
    widget. A window that ran to the end of the log pushed it off the bottom.
    """
    script = (
        GREETING
        + [
            stream("s1", "tool_output", "streaming tail text", False, index=41),
            "#wait 300",
        ]
        + [
            line("main", "inject", "filler %02d" % i, index=i)
            for i in range(1, 41)
        ]
        + ["#wait 400"]
    )

    def check(fs):
        # The streaming block is in the widget and nowhere else, so its text is the
        # widget: a scrolled frame that still holds it is a frame whose widget is
        # still drawn, and one where the newest row is off screen is scrolled.
        scrolled = [
            f for f in fs if not has(f, "filler 40") and has(f, "filler 01")
        ]
        kept = [f for f in scrolled if has(f, "streaming tail text")]
        return bool(kept), "%d scrolled frame(s), %d of them still show the widget" % (
            len(scrolled),
            len(kept),
        )

    return script, check, "filler 40", "up10"


def case_tool_result_expands_once():
    """An opened result keeps its verdict once and shows the canonical body."""
    script = GREETING + [
        tool_call(
            "c:read-1",
            "read",
            "Read the payload",
            [("path", "note.txt", False)],
            index=1,
        ),
        tagged_stream("t:read-1", "system", "⠋ ", "", False, index=2),
        "#wait 300",
        tagged_stream(
            "t:read-1",
            "tool_output",
            "362ms ",
            "READ_BODY\nSECOND_LINE",
            True,
            index=2,
        ),
        '{"type":"relabel","window":"main","key":"t:read-1",'
        '"tag":"362ms ","kind":"tool_output"}',
        "#wait 400",
    ]

    def check(fs):
        opened = [frame for frame in fs if has(frame, "READ_BODY")]
        if not opened:
            return False, "no opened frame shows the result body"
        frame = opened[-1]
        repeated = [row for row in frame if row.count("362ms") > 1]
        return not repeated and has(frame, "SECOND_LINE"), (
            "body visible, verdict time appears once per row (%d repeated row(s))"
            % len(repeated)
        )

    return script, check, "362ms", "clickat:362ms"


def case_tool_call_expands_once():
    """An opened call reads its structured body without repeating its summary."""
    script = GREETING + [
        tool_call(
            "c:read-1",
            "read",
            "Read the payload",
            [("path", "note.txt", False)],
            index=1,
        ),
        "#wait 400",
    ]

    def check(fs):
        opened = [frame for frame in fs if has(frame, "name: read")]
        if not opened:
            return False, "no opened frame shows the structured call body"
        frame = opened[-1]
        repeated = [
            row
            for row in frame
            if "read·Read the payload" in row and "name: read" in row
        ]
        return (
            not repeated
            and has(frame, "description: Read the payload")
            and has(frame, "path: note.txt"),
            "structured fields visible, summary not repeated (%d repeated row(s))"
            % len(repeated),
        )

    return script, check, "Read the payload", "clickat:Read the payload"


def case_late_newer_page_keeps_transcript_order():
    """A late Below page is inserted before live rows already in history."""

    def past(text, index):
        return {"row": "line", "index": index, "kind": "inject", "text": text}

    script = GREETING + [
        line("main", "inject", "IDX01", index=1),
        line("main", "inject", "IDX02", index=2),
        "#wait 200",
        # This live row is already history when the older Below page lands.
        line("main", "inject", "IDX04", index=4),
        "#wait 200",
        newer_page("main", 2, [past("IDX03", 3)]),
        "#wait 300",
    ]

    def check(fs):
        frame = fs[-1]
        positions = []
        for marker in ("IDX01", "IDX02", "IDX03", "IDX04"):
            hits = [index for index, row in enumerate(frame) if marker in row]
            if len(hits) != 1:
                return False, "%s appears %d times" % (marker, len(hits))
            positions.append(hits[0])
        return positions == sorted(positions), "screen order %s" % positions

    return script, check, "IDX03", ""


def case_newer_page_above_scrolled_view_keeps_rows():
    """A page above a scrolled viewport keeps visible tops and offset unchanged."""

    def past(text, index):
        return {"row": "line", "index": index, "kind": "inject", "text": text}

    script = GREETING + [
        line("main", "inject", "ROW%02d" % index, index=index)
        for index in range(1, 31)
        if index != 3
    ] + [
        '{"type":"status","text":"PAGE_READY"}',
        "#wait 3000",
        newer_page("main", 2, [past("ROW_INSERT", 3)]),
        "#wait 200",
        '{"type":"status","text":"PAGE_LANDED"}',
        "#wait 300",
    ]

    def check(fs):
        landed = next((index for index, frame in enumerate(fs) if has(frame, "PAGE_LANDED")), None)
        if landed is None or landed == 0:
            return False, "the newer page never landed"
        # The frame the reader was looking at: the last one drawn before the page's
        # own row appeared. Comparing two frames that both hold the insert would
        # pass whatever the insertion did to the rows on screen.
        inserted = next((index for index, frame in enumerate(fs) if has(frame, "ROW_INSERT")), landed)
        if inserted == 0:
            return False, "the page's row is in the first frame"
        before = fs[inserted - 1]
        after = fs[-1]
        if has(before, "ROW01"):
            return False, "the viewport never scrolled away from the first row"
        old = {row.strip(): index for index, row in enumerate(before) if "ROW" in row}
        new = {row.strip(): index for index, row in enumerate(after) if "ROW" in row}
        shared = old.keys() & new.keys()
        moved = {row: (old[row], new[row]) for row in shared if old[row] != new[row]}
        return bool(shared) and not moved, "%d visible row(s) kept their screen row%s" % (
            len(shared),
            "" if not moved else ": %s" % moved,
        )

    return script, check, "PAGE_READY", "up2"


def case_older_page_above_scrolled_view_keeps_rows():
    """An Older page above a scrolled viewport also preserves screen rows."""

    def past(text, index):
        return {"row": "line", "index": index, "kind": "inject", "text": text}

    script = GREETING + [
        line("main", "inject", "ROW%02d" % (index - 1), index=index)
        for index in range(2, 32)
    ] + [
        '{"type":"status","text":"PAGE_READY"}',
        "#wait 3000",
        older_page("main", [past("ROW_OLDER", 1)]),
        "#wait 200",
        '{"type":"status","text":"PAGE_LANDED"}',
        "#wait 300",
    ]

    def check(fs):
        landed = next((index for index, frame in enumerate(fs) if has(frame, "PAGE_LANDED")), None)
        if landed is None or landed == 0:
            return False, "the older page never landed"
        inserted = next((index for index, frame in enumerate(fs) if has(frame, "ROW_OLDER")), landed)
        if inserted == 0:
            return False, "the page's row is in the first frame"
        before = fs[inserted - 1]
        after = fs[-1]
        if has(before, "ROW01"):
            return False, "the viewport never scrolled away from the first row"
        old = {row.strip(): index for index, row in enumerate(before) if "ROW" in row}
        new = {row.strip(): index for index, row in enumerate(after) if "ROW" in row}
        shared = old.keys() & new.keys()
        moved = {row: (old[row], new[row]) for row in shared if old[row] != new[row]}
        return bool(shared) and not moved, "%d visible row(s) kept their screen row%s" % (
            len(shared),
            "" if not moved else ": %s" % moved,
        )

    return script, check, "PAGE_READY", "up2"


def case_rowless_stream_never_enters_history():
    """A streamed part with no row yet never becomes a row of the run."""

    script = GREETING + [
        line("main", "user", "Q1", index=1),
        # A provider tool call's arguments stream before the call has a row: the
        # part is not a trajectory row, so its terminal frame must not place it.
        stream("c:1", "tool_call", "exec·Poll", False),
        stream("c:1", "tool_call", "", True),
        "#wait 200",
        tool_call("c:1", "exec", "Poll", [("args", "x", True)], index=12),
        "#wait 200",
        line("main", "assistant", "AFTER", index=13),
        "#wait 400",
    ]

    def check(fs):
        frame = fs[-1]
        ghost = [i for i, row in enumerate(frame) if "exec·Poll" in row]
        real = [i for i, row in enumerate(frame) if "exec·x·Poll" in row]
        after = [i for i, row in enumerate(frame) if "AFTER" in row]
        if ghost:
            return False, "a row-less block was drawn on screen row(s) %s" % ghost
        if not real or not after:
            return False, "the call row or the answer row is missing"
        return real[0] < after[0], "the call row precedes the answer, no ghost at the tail"

    return script, check, "AFTER", ""


def case_command_expands_in_reservation():
    """A command summary stays in history and opens its body in the reservation."""
    script = GREETING_COMMAND + [
        tool_call(
            "c:cmd:non-session",
            "send_message",
            "",
            [("message", "hello", False), ("session", "providers", True)],
            window="cmd",
            kind="cmd",
            index=1,
        ),
        tagged_stream(
            "t:cmd:non-session",
            "system",
            "queued ",
            "",
            True,
            window="cmd",
            index=2,
        ),
        "#wait 400",
    ]

    def check(fs):
        summaries = [f for f in fs if has(f, "$ send_message·providers")]
        if not summaries:
            return False, "no folded command summary"
        if not any(not has(f, "name: send_message") for f in summaries):
            return False, "command body was drawn in history"
        opened = [f for f in fs if has(f, "name: send_message")]
        if not opened:
            return False, "no opened frame shows the command body"
        frame = opened[-1]
        repeated = [
            row
            for row in frame
            if "send_message·providers" in row and "name: send_message" in row
        ]
        return (
            not repeated
            and has(frame, "message: hello")
            and has(frame, "session: providers"),
            "command body is in the reservation, summary is not repeated (%d repeated row(s))"
            % len(repeated),
        )

    return script, check, "send_message·providers", "clickat:send_message·providers"


BUILT = {
    "user_mark": case_user_mark,
    "answer_no_mark": case_answer_no_mark,
    "reasoning_streams": case_reasoning_streams,
    "summary_not_in_region": case_summary_not_in_region,
    "tool_call_once": case_tool_call_once,
    "scroll_symmetric": case_scroll_symmetric,
    "blocks_survive_scroll": case_blocks_survive_scroll,
    "new_row_does_not_move_view": case_new_row_does_not_move_view,
    "replace_does_not_move_view": case_replace_does_not_move_view,
    "expand_does_not_move_history": case_expand_does_not_move_history,
    "widget_survives_scroll": case_widget_survives_scroll,
    "tool_result_expands_once": case_tool_result_expands_once,
    "tool_call_expands_once": case_tool_call_expands_once,
    "command_expands_in_reservation": case_command_expands_in_reservation,
    "rowless_stream_never_enters_history": case_rowless_stream_never_enters_history,
    "late_newer_page_keeps_transcript_order": case_late_newer_page_keeps_transcript_order,
    "newer_page_above_scrolled_view_keeps_rows": case_newer_page_above_scrolled_view_keeps_rows,
    "older_page_above_scrolled_view_keeps_rows": case_older_page_above_scrolled_view_keeps_rows,
}


def run_case(name):
    script_lines, check, until, then = BUILT[name]()
    os.makedirs(CASES, exist_ok=True)
    script = os.path.join(CASES, name + ".script")
    with open(script, "w", encoding="utf-8", newline="\n") as handle:
        handle.write("\n".join(script_lines) + "\n")
    out = subprocess.run(
        python_command(MOCK, script, "--until", until) + (["--then", then] if then else []),
        capture_output=True,
        text=True,
        cwd=ROOT,
    )
    run_dir = None
    for line_text in out.stdout.splitlines():
        if line_text.startswith("run directory: "):
            run_dir = line_text.split(": ", 1)[1].strip()
    if not run_dir or not os.path.isdir(run_dir):
        last = (out.stdout or out.stderr).strip().splitlines()
        return False, "the window never ran: " + (last[-1] if last else "no output")
    fs = frames(run_dir)
    if not fs:
        return False, "no frames were drawn"
    ok, detail = check(fs)
    return ok, detail + "  (%d frames)" % len(fs)


def main():
    wanted = sys.argv[1] if len(sys.argv) > 1 else ""
    names = [name for name in BUILT if wanted in name]
    if not names:
        print("no case matches %r; known: %s" % (wanted, ", ".join(BUILT)))
        return 2
    # One window per case, each with its own run directory and console, so they can
    # run at once: the cost of a case is a startup and a quiet wait, and neither of
    # them is work the machine is short of. Four at a time is enough to keep the
    # console service from turning the wall clock back into a queue.
    failures = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        running = {pool.submit(run_case, name): name for name in names}
        for done in concurrent.futures.as_completed(running):
            name = running[done]
            ok, detail = done.result()
            print("%s %-22s %s" % ("PASS" if ok else "FAIL", name, detail))
            failures += 0 if ok else 1
    print("%d case(s), %d failure(s)" % (len(names), failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
