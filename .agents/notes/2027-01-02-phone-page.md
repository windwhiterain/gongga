# 2027-01-02 — the phone page (`crates/webui`)

**Superior's verdict (this turn):** revive `crates/webui`, but for the phone only. Not a
copy of the TUI: no streaming, the core rows only, since the phone is a glance from bed.
The user first asked for an Android app, then chose the far lighter shape — the host on
the PC and the phone's browser on it — after seeing that the page alone needs no JDK,
Android SDK, Gradle or NDK.

## What was decided

- `crates/webui` (`gongga-webui`) is the PC host of 2026-11-18 with two changes:
  `--bind` may name a LAN address, and every request carries a token minted at start
  (printed in the URL, then kept as a cookie). The old "loopback only" rule became
  "loopback, or LAN with the token" plus the same Host/Origin check.
- A newer page wins: the new attach kicks the attached window and waits for its child
  to end before starting its own (`docs/notes/webui-window.md`).
- The page (`crates/webui/web/`) draws five row kinds — user lines, assistant
  documents (only when `done`), tool calls as one line, errors/warnings, and a toast
  for `Stopped` — and drops everything streaming, reasoning, tool output, the command
  window, outline and completion. It keeps the input line and a stop button, as asked.
- No Android project: `docs/notes/webui-*.md` hold the source notes, DESIGN §1 the
  section.

## Verification (worktree `.worktrees/phone-webui`)

Real processes: a disposable server on a throwaway home (protocol 15, fake LLM), the
host, its `gongga-client` child, and a real browser (headless Edge over CDP). The
host was first pointed at the live home and refused the wire (it speaks 15, the live
server 14) — so the run used its own server.

- HTTP: `/` without token 403; `/?t=` 200 with `Set-Cookie`; assets 403 without the
  cookie, 200 with it; an upgrade with a foreign `Origin` is 403.
- WebSocket: frames arrive (`layout`, `status`, `render`, `note`); a reload's second
  attach closes the first with 4001 `another page attached` and the newer one gets
  frames.
- A turn typed into `Submit`: `/set_session{...}` creates `probe`, a plain `hello`
  comes back as a run row (`replace`), a `tool_call` frame arrives, and the answer
  `document` arrives with `done: true`.
- Browser: the list draws `probe`; the row is clickable; the transcript draws the
  earlier answer and the tool call line (`⚙`); typing `from the phone` and pressing
  send draws the user row and the second turn answers.

Gates: `cargo build` 0, `cargo build -p gongga-webui` 0, `cargo fmt --check` 0,
`comments-check` 0, `test-layout-check` 0 (13 packages), `scripts/git_check.sh` 0.

## Not done, on purpose

Attachments, file preview (`FetchPath`), outline, completion, multiple sessions at once,
Evolve handoff UI, and an Android app/WebView shell.
