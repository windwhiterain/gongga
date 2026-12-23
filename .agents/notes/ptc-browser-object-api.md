# PTC object layer, option B: browser Browser/Tab + cmd refusal for Python objects

Session `ptc`, 2026-12-23. User verdicts: chose B (browser), "如果agent用cmd call了这些返回
非序列化对象的python API，harness要提示…应当在ptc里使用", "用 cmd call 的时候如果返回非
序列化对象，cmd 要报错", "直接改 ~/.agents/gongga-agents 就行".

## 1. browser skill — stateful objects (community source main `ed4bbff`)

Edited in `~/.agents/gongga-agents/skills/browser` first (user's instruction: the copy in
use, `~/.agents/skills/browser` symlinks into it), then moved to the community SOURCE
repo's `main` (`/c/resource/gongga/gongga-agents`, commit `ed4bbff`, pushed to github).
The clone's `local` was reset to `main` — no private commit left. A feature change never
belongs on `local` (AGENTS: `local` is the machine's private override only; the source
repo has no local branch). `publish.sh agents --check` exit 0.

- `browse.py`: every verb prints one JSON object; tabs are addressed by **CDP target id**
  (`--target T`, from `Target.getTargetInfo`); `--port` overrides the recorded port; verbs
  `open/goto/text/html/click/type/press/shot/find/tabs/cookies/sniff/seed`. Removed the
  CHOICE_FILE "remembered current tab" and the `use` verb — the handle replaces the hidden
  state. `open` returns `{target, url, title}`; data verbs return their data.
- `__init__.py`: `Browser` (port + mode) and `Tab` (target id; `url`/`title` follow the last
  call). `browser.start()/attach()` answer a `Browser`; `b.open(url) -> Tab`,
  `b.tabs() -> [Tab]`, `b.tab(fragment) -> Tab`, `b.cookies()`, `b.sniff()`, `b.seed()`;
  `t.goto/text/find/click/type/press/shot/html`. Lifecycle verbs stay plain functions:
  `status()` returns a JSON dict (cmd-safe), `doctor()/stop()/close()` return text.
  Driver output is captured (`subprocess.run(capture_output=True)`) — no fd-1 leak into the
  PTC protocol stream. Classes are excluded from the cmd manifest (`gongga_skill.functions`
  skips classes), so no command rows appear for them.
- `SKILL.md` rewritten for the object API; error table updated (`the tab is gone: ...`).
- A dead target id is said as itself: `the tab is gone: closed, or the browser restarted`.

## 2. harness — cmd call refusing a Python-object answer (ship content cc96e99)

`ship/skills/harness-python/gongga_skill.py::render`: a non-JSON-serializable answer raises
ValueError naming the object type and the door that takes it; main prints it as one line
(`gongga_skill: ...`, exit 2), which `tools/skill.rs` composes into the cmd answer with
`[exit status 2]` and ok=false. No protocol bump (error wording only).

## Verification (all real observations)

- Runner direct (source gongga_skill.py): `status` -> `{"mode": null, "port": null, "up":
  false}` exit 0; `start` -> `gongga_skill: the answer is a Python object, not JSON (Object
  of type Browser is not JSON serializable); a command call carries JSON -- use this
  function in PTC (`run_code`) instead` exit 2.
- PTC live (new kernel `gongga-ptc.cmd/browser`, fresh import): `browser.start()` ->
  `Browser(port=64691, mode='own')`; `b.open(file:///.../index.html)` -> `Tab`; `t.text()`,
  `t.find()` (real link row), `t.click("a")` -> url/title become second.html / "second
  page", `b.tabs()`, `b.tab("second")` same target, `t.shot()` -> real 3313-byte png;
  `browser.stop()` -> `stopped the browser on port 64691`, status up false.
- Live end-to-end after `update_ship` (server build 3dd43b1fc485, pid 68108 — the fixed
  fetch ran and settled the home at aabe415e): `cl.call("start", skill="browser")` ->
  ok=false, `gongga_skill: the answer is a Python object, not JSON ... use this function
  in PTC (`run_code`) instead` + `[exit status 2]`.
- Publish: ship content `cc96e99` pushed to origin main (39=39, in agreement).

## Open

- LOCAL.md deleted from the community source main (`c2ed32e` file + model_pool reference,
  `a290422` README link); clone synced to `a290422`. No LOCAL.md or reference remains.
- The object layer changes the skill's public functions: other docs referencing
  `open_url/use/...` (if any) need the new names.
