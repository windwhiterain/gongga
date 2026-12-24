# Browser use + computer use: design re-review

2026-12-24, session `cu` (continuation). Status: **review only — no code, no content, no
protocol change.** Builds on `2026-12-24-cu-design.md` (the CU design, still awaiting the
user's scope verdict) and reviews it together with the browser skill, which already landed
its object layer (`ptc-browser-object-api.md`, community commit `ed4bbff`).

**Verdict 3 (2026-12-24, later):** resources on one device are shared by every session and
even other harnesses, so their usage state belongs to an **independent state manager** —
not to any harness or channel. The CU note's §3 and this note's F1/F2/§4 are corrected
accordingly; the owner is a standalone system daemon taking the approved LSP daemon's
shape (`2026-12-02-lsp-daemon-plan.md`).

New observations this turn: dsh's `browser-use` packages and the pinned upstream tool
surfaces; gongga's `browser` and `computer_use` community sources re-read at
`gongga-agents` HEAD `4448c95`.

## 1. What dsh's browser-use actually is

Unlike CU (one package with its own `cua` protocol), browser-use is **a registry plus three
opt-in experimental providers**; the shared service owns only exclusive provider
registration (`packages/browser-use/browser-use/src/index.ts`, `docs/subsystems/browser-use.md`).

| Provider | Pin | What the model sees |
| --- | --- | --- |
| Playwright MCP | `@playwright/mcp 0.0.80` | upstream tools under `mcp__playwright-mcp__<tool>` |
| Chrome DevTools MCP | `chrome-devtools-mcp 1.9.0` | upstream tools |
| Stagehand native | pinned SDK | `stagehand_act / observe / extract / navigate / screenshot / tabs` |

The Playwright surface (read from the pinned package's README, the generated tool list):

- `browser_snapshot` — accessibility snapshot with element refs; its own description says
  **"this is better than screenshot"**; optional `boxes` are viewport CSS pixels.
- `browser_find` — search the snapshot for text/regex, returns matching nodes **with their
  refs** and a few lines of context: cheap locate without the whole tree.
- `browser_click / browser_type` — `target` = "exact target element reference from the page
  snapshot, **or** a unique element selector"; `element` = human-readable description.
- `browser_verify_element_visible / verify_list_visible / verify_text_visible / verify_value`
  — verification is its own verb family.
- `browser_wait_for` — `text` / `textGone` / `time`.
- `browser_tabs`, `browser_mouse_click_xy` (pixel fallback), `browser_run_code_unsafe`.

Stagehand's `act/observe/extract` are natural-language operations run by a **separately
configured second model** inside the browser extension; the pinned SDK supports
OpenAI/Anthropic/Google/Groq/Cerebras and **explicitly not DeepSeek endpoints**; token
accounting is outside dsh's session usage.

Ownership rules (`docs/subsystems/browser-use.md`): a launched browser belongs to one live
Session and dies with it; reload/fork starts fresh (cookies and tabs are not restored from
the log); an attached browser is reserved for one Session **within one provider instance** —
other processes and the human user are outside the reservation; a busy attachment makes the
session continue **without** a browser, no retry; cancellation cannot undo delivered input.
CU and browser are separate capabilities: `cua.getCapabilities()` reports `browser: false`.

**Prior conclusion, stated honestly:** for CU the "trained vocabulary" argument is about
dsh's own `cua` names (inference, no model card — see the CU note §1). For browser, dsh
ships *upstream* vocabulary, so the prior to match is the industry-wide Playwright-MCP
shape: **snapshot → ref → act by ref, verify from fresh state**. That prior is better
supported than anything dsh designed itself, and matching it costs nothing.

## 2. Where gongga's browser skill stands (verified)

Community source `gongga-agents/skills/browser/` at `4448c95`:

- Object layer landed (`ed4bbff`): `Browser(port, mode)` / `Tab(CDP target id)`; handles are
  durable and lazily validated (`the tab is gone: closed, or the browser restarted`); no
  hidden "current tab". **This is the CU design's durable-id principle (§3.3) already
  working in production** — the browser is the precedent that validates it.
- cmd surface is lifecycle only (`schema.json`: start/attach/status/doctor/stop/close);
  every page verb is PTC-only, and object answers are refused at the cmd door. Consistent
  with the CU note §3.8 "one surface".
- Headless by default: least disruption is **structural**, not a prose level the model must
  remember — stronger than CU's level system.
- `attach` consent is structurally human-gated: the `edge://inspect` toggle and the
  browser's own Allow dialog are steps only the person can do.
- The browser process is resident and survives server restarts; discovery is a
  machine-global record (`~/.agents/browser/port` + `mode`). But the **driver is ephemeral**:
  every verb spawns `uv run browse.py` — fresh Python, fresh playwright resolution, fresh
  CDP connection, 0.5–2 s per action (the SKILL.md says so itself).

## 3. Findings

**F1 — No lease on the browser; the CU design's §3.5 has no browser counterpart.**
The port/mode record is machine-global: any session's `start()` shares the instance, any
session's `stop()` kills it under another session's feet, and two sessions can interleave
actions on one tab. dsh at least reserves an attachment per session and serializes calls
per session; gongga has neither. The browser is a machine-scoped device exactly like the
desktop, so the CU design's own logic demands the same lease here, issued by the
independent device daemon (verdict 3), not by any harness or channel: one writer at a
time, readers free. This is the largest gap shared by both surfaces.

**F2 — The two designs disagree on ownership, and the browser pays for it per action.**
CU draft: a channel-owned service. Browser: a resident *process* plus disk record, with
nothing holding the CDP connection between calls. Consequences: no event subscriptions
(page load, dialog opening, tab destroyed), no home for the lease or activity facts, and
a process spawn + handshake per verb. **Verdict 3 settles the owner: an independent state
manager, not a harness or channel.** The existing wheel is the approved LSP daemon
(`2026-12-02-lsp-daemon-plan.md`): a standalone system daemon with a user-local registry,
OS-released StartLock, token-checked loopback JSON-lines protocol and subscriptions,
explicitly shared by other harnesses. The browser driver takes that shape: a device
daemon holding CDP (the browser process itself stays owned by profile-directory identity,
as `lifecycle.sh` already does); the port/mode files become the daemon registry record;
the gongga skill and PTC facade are clients. Then lease, durable handles, act+verify,
waits-as-subscriptions, error names and screenshot artifacts are one mechanism serving
both skills. Concrete win today: a JavaScript dialog currently blocks clicks until
timeout with no notice; a subscribed daemon reports `Page.javascriptDialogOpening` as it
happens.

**F3 — Browser targeting misses the prior: the model authors CSS selectors.**
`t.click(selector)` / `t.type(selector, …)` require the model to *write* a selector;
`t.find()` returns only links (text/href), so buttons and inputs are unreachable without
guessing. The skill's own error table documents the failure mode
(`cannot click <sel>: Timeout … → t.find() to see the real text`). The upstream prior is
snapshot → ref → act by ref, with selector and pixel as fallbacks — the same ladder the CU
design keeps for the desktop (`invoke(id)` > `click(id)` > `click(x, y)`). Adding
`t.snapshot()` / ref-returning `t.find()` / `t.click(ref)` unifies targeting across both
surfaces: **one tree-with-durable-ids mechanism, desktop and web**. If pixel clicks are
added, the coordinate frame must be declared the way CU §4 declares screenshot-pixels
(upstream's boxes are viewport CSS pixels — a different frame, say so).

**F4 — No act+verify on the browser.** `click/type` return `self` with url/title refreshed:
navigation is visible, in-page effect is not; the model must re-read. Upstream ships four
`browser_verify_*` verbs; the CU design bundles the diff into the action's answer. The same
superset-return principle applies: an action answers with what changed (url/title, a cheap
DOM-change fact or snapshot diff), or `changed: false`.

**F5 — Errors are prose, not a name table.** `browser.Refused` one-liners (mixed languages)
against the CU design's closed error-name set. One shape across both devices:
`TAB_GONE / BROWSER_DOWN / ATTACH_DENIED / LEASE_HELD / TARGET_NOT_FOUND / …`, each with its
prescribed next move. (Upstream Playwright has no stable name table either — this is our
improvement, consistent with CU §4, not a prior to match.)

**F6 — Stale catalog description, concrete and fixable.** `computer_use/SKILL.md`
frontmatter still advertises creating/switching virtual desktops and moving windows there;
that feature was deleted in community commit `acd5f22` ("drop virtual desktops, they never
isolated anything"). The description is the gate the model reads before loading the body —
it currently promises a capability that does not exist. Fix in the community source repo
(small content commit), never in the installed copy.

**F7 — Stagehand's second model: reject, with reason.** `act/observe/extract` via a
separately configured model breaks one-loop/one-accounting, the pinned SDK does not even
accept DeepSeek endpoints, and gongga's PTC already covers programmatic composition. If a
natural-language `act(instruction)` is ever wanted, it must run on the session's own model.
Recorded as rejected so the next reader does not re-propose it.

**F8 — What to keep from dsh's browser side (priors and principles).**
snapshot-before-screenshot ("better than screenshot": text tree first, image when needed);
find-with-context as the cheap locate; verify from fresh state; "page content is untrusted
data"; "cancellation cannot undo delivered input" stated explicitly; tab handles by id;
"browser state is not restored from the session log" — which is the CU note's
"effects, not handles" principle, already aligned.

**F9 — Re-review of the CU note itself.**
- §3.4's read-first **server check is the weakest part**: a "skill was read" flag still does
  not prove policy was followed, and the browser shows the stronger alternative — make the
  safe path structural (headless by default; background-only input routes below the allowed
  level; consent gates only a human can open). Keep the flag as a cheap nudge, but the
  fact-driven level gate is the enforcement; do not sell the flag as one.
- §3.3 durable ids: CDP target ids are machine-issued and stable; UIA runtime ids are less
  stable, so the signature + candidate fallback stays as designed. The browser precedent
  confirms lazy validation is enough — no change.
- §6 staging: the browser object layer means stage C's object part already exists for one
  device. CU stage C should reuse that shape (`Browser/Tab` ↔ `Desktop/Window`), and
  `ptc-stateful-skill-api.md` item 2 (`computer_use → Window`) should be merged into the CU
  note as one proposal instead of two pending ones.
- §8 open questions stand; this review adds a fourth: does the device-channel pattern own
  the browser driver too (F2), and in which stage?

## 4. Proposed unified shape (rewritten after verdict 3)

One **independent device-daemon pattern** — the approved LSP daemon's shape — two skills
with their own vocabularies; every harness, gongga included, is a client:

| Shared mechanism | Desktop (`computer_use`) | Web (`browser`) |
| --- | --- | --- |
| independent system daemon, outlives every harness | desktop daemon (new) | browser daemon holding CDP (promote `browse.py`) |
| daemon-issued lease: one writer, readers free, cross-harness | desktop lease | browser lease (attach: the human is outside it — say so) |
| durable ids, lazy validation | UIA id + signature | CDP target id (already), element refs (new) |
| act+verify superset return | tree diff | url/title + change fact |
| waits as subscriptions | window/tree conditions | load/dialog/navigation events |
| error name table | CU §4 names | F5 names |
| screenshots as addressable artifacts | `@image(...)` | `t.shot()` path (already) |
| structural least disruption | background routes first | headless by default (already) |

Vocabulary stays per-surface: `cua` names for the desktop (the inferred trained prior),
snapshot/ref names for the web (the upstream prior). Nothing is copied from dsh's ownership
model — session-owned browsers are exactly the compromise the CU note §2 rejects.

## 5. Decisions asked

1. Confirm the independent device-daemon unification (verdict 3 applied): the daemon owns
   the native connection and is the one writer (the LSP shape), not a thin lease broker
   with per-harness workers; and does the browser daemon land now, later, or never (F2)?
2. Browser snapshot+ref targeting (F3/F4): same stage as CU's durable ids, or earlier? It
   is independent of the channel work and fixes a documented failure mode.
3. Fix the stale `computer_use` description now (F6, small community-source commit)?
4. CU staging A/B/C (CU note §8) still open; if B, include the browser lease in its scope —
   it is the same mechanism (F1).

## Process note

The two channel rows left from the archived turn (`bash/default` pid 73272, `b53` pid 66376)
were checked with `Get-CimInstance Win32_Process`: both processes are dead; the rows are
stale records, nothing to kill. This turn's channels ended with their commands.