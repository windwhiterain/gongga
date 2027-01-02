# 2027-01-02 — the phone page's new-session form (`crates/webui`, `crates/client`)

**Superior's verdict (this turn):** the phone page gets a new-session UI, because a phone
with a picker for the model, the thinking level and a few skills is what an agent app
feels like. Three choices were put to the user and answered:

1. **What "inject a skill" means — `@skill(...)` in the session's first message**, not
   `import_skill`. The installed skills are already in a session's roots, so an import
   would change nothing about how a name resolves; the reference is what puts the
   skill's body into the prompt index (`ship/skills/prefix-cache`).
2. **The list of skills offered lives in the page** — `web-search`, `multimodal`,
   `browser` (the user's own examples), not a server-published list.
3. **The creation writes the skills themselves as the first message**, with
   `continue: false`; the operator is not asked for a first message. So no turn starts
   and the user's own first line is the second message, which is what the turn answers.

## What was built

- `crates/client/src/render_wire.rs`: `RenderMessage::Choices { models, default_model }`
  (`ModelChoice { model, thinking }`), `UiIntent::Choices`, and
  `UiIntent::NewSession { name, model, thinking, skills }`.
- `crates/client/src/catalog.rs`: `model_choices` reads the greeting's model table and
  the thinking levels out of the published `new_session` schema's
  `config.model_config.thinking` accepts table; `default_model` is the greeting's.
- `crates/client/src/lib.rs`: `Client::choices`, `Client::start_session` (one
  `new_session` command carrying `model_config`), the pending-by-command-id table, and
  `queue_skills_context` (one `send_message` with `continue: false` and one
  `@skill(<name>)` line per skill). A refused `new_session` becomes a `note`, because a
  form draws no command window. `take_queued` hands the runtime the message the client
  owes the server; the runtime sends it after applying the frame that queued it, and
  `set_offline` drops it — it is not the operator's line, so nothing is given back.
- `crates/client/src/runtime.rs`, `main.rs`, `crates/tui/src/run.rs`,
  `crates/desktop/src/model.rs`: the two intents handled, `Frontend::show_choices`
  added, and the TUI/desktop ignore the new frame (both type command lines).
- `crates/webui/web/`: the form screen (`#/new`), the ＋ button, the two selects filled
  from `Choices`, three skill checkboxes, and the rule that a created name is navigated
  to once `Layout.listed` carries it; an `error` note frees the form again.

## What a new session looks like in the page

`new_session` and `send_message` are harness-state commands, so the server stores their
command rows in the session's transcript (`persist_command`); the page draws them as
the `⚙` one-liners it draws for any tool call, then the user line with the resolved
pointers. Nothing in the client hides them, and the same rows are in the TUI.

## Verification (worktree `.worktrees/phone-new-session`)

Script in `.dev/phone-new-session/` (not committed): a disposable server on a throwaway
home (roster with one model that publishes levels and one that does not, fake LLM), the
host, its client child, a Node WebSocket driver and headless Edge over CDP. All PASS:

- `choices` names both models; `fake/flash-fake` offers `["none","low","high","default"]`
  and `fake/plain-fake` offers `[]`; `default_model` is `fake/flash-fake`.
- `new_session` created `probe1` with model and level; the session carries
  `thinking_effort: high`; its first message is the two `@skill(...)` references, spelled
  to their `SKILL.md` paths; the fake LLM saw no request (no turn started).
- A second `new_session` with the same name is refused into an `error` note and writes
  no context (checked: the note names the taken name and carries no `@skill(browser)`).
- In the browser: the form opened and got the roster, the thinking picker drew that
  model's levels with `default` chosen, three skill boxes, creating navigated to
  `#/s/probe2`, the transcript drew the skills' first message, and a line typed after
  it started a turn that was answered; the request carried `@skill(web-search)`.

Gates: `cargo build`, `cargo build -p gongga-webui`, `cargo fmt --check`, `comments-check`,
`test-layout-check`, `scripts/git_check.sh`, `scripts/submodule_clean_check.sh`.

`cargo build -p gongga-desktop` fails on `crates/desktop/src/pipe.rs:65`: an `Args`
initializer missing `evolve_phase` and `evolve_spawn_server` — already broken on `main`,
not touched here (desktop is not in default-members).
