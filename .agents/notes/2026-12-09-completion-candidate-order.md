# Completion candidates: special, sticky, recently used

Session: `sticky_complete`

## The rule (user, 2026-12-09)

> complete的候选项顺序：1. 特殊（如自身项）2. sticky value 3. 最近使用

A value's candidates are listed in this order:

1. what is special to the place -- the path already typed (the "self" item), the
   `remote://` prefix, a machine's starting directory, the `{}` an object field
   opens with, what a leaf with no list owes;
2. the sticky value of the type that governs the place;
3. the values that type was used with before, newest first;
4. whatever the source lists, in its own order (a prefix match still first).

Proposed for SPEC (`## UI` / `cmd_input`, not written: SPEC is the user's to edit):
`auto complete (match candidates in any char position): special to the place, then
the sticky value, then recently used, then the rest.`

## What the rule did not say, and what was chosen

- **"Used" is SPEC's own word for it.** "Use argument with certain type will set
  the sticky value": a use is what writes a sticky entry from a line or a click --
  a session a command or a click named, a setting an accepted `set_session` /
  `new_session` stated. `set_sticky` states an entry by hand and is not a use.
  So "recently used" is the history of the sticky entry, kept per kind.
- **Where it lives:** `client.toml`, `used_cmd_arguments[{name, value}]`, beside
  `sticky_cmd_arguments`. No cap (AGENTS: setting a limit is forbidden): a value
  leaves when the file is edited. `client::used::Used` keeps each kind newest
  first (`BTreeMap<(kind, Reverse(place))>` plus the place of each value), so one
  kind's list is a range and a repeated use is one lookup.
- **Which type governs a leaf:** the leaf's own kind, else the nearest field above
  it that states one (`model` under `model_config`, `cwd` under `workspace`,
  `dream` under `config`). An outer slot is asked only while the nearer ones state
  nothing here -- the fill's precedence, the narrower entry first.
- **A remembered value never overrides the source.** Where the source names a set
  (sessions, models, a static list, `accepts`), a remembered value stands only as
  one of its candidates -- it moves that candidate up, and a session that is gone
  or a model the roster retired is not offered. Where the source lists a place
  (paths, nothing), a remembered value is a candidate of its own, and must answer
  the typed fragment the way that source's candidates do (a path by its front).
- **A whole structured value is remembered too:** at `config`'s own value place,
  `{}` is first and the sticky `config` object, then earlier used ones, follow.
- The right-hand column of the popup says `sticky` or `recent` for those two.
- `set_sticky{"type":…,"value":` completed nothing in the JSON form (the "first
  positional" reader saw only `--type`/`--value` words). It now reads the type
  through the one binder, so the value completes, and remembers, as that type.

## Implementation

- `client/src/complete.rs`: `Rank { Special, Sticky, Recent, Source }` on `Item`
  (never serialized: the list reaches a front-end already ordered).
- `client/src/used.rs`: `Used`.
- `client/src/sticky_value.rs`: the fill's one walk (`value_of`), moved out of
  `window_state`, and `Slot::stated` -- one entry's value at a leaf.
- `client/src/window_state.rs`: `Sticky` holds the used history and writes both
  sections in one save; `State::set_sticky` is a use (entry + newest use),
  `change_sticky` stays the hand-set one.
- `client/src/window_sync.rs`: `settle` writes an accepted command's stated values
  as uses; `sync` hands the entries and the history to both catalogs.
- `client/src/catalog.rs`: `values` builds special, remembered, then the source's
  own list and sorts by `Rank`; `members` is the set a source can name;
  `lineage`/`remembered` pick the governing kind; `first_positional` binds.

## Verification (731bdad7, the code under test)

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 1 on the existing baseline, 141
  violations in this tree and 141 in main; the changed files alone: `catalog.rs`,
  `complete.rs`, `used.rs`, `sticky_value.rs`, `window_state.rs`, `window_sync.rs`,
  `window_command.rs` at 0, `lib.rs` at its own 16 (unchanged).
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/sticky_complete_selftest.sh`: exit 0, `PASS · 5s · build 731bdad7`.
  One real server, one real `gongga-client` pipe asked with `complete` intents; the
  order it answered with, per scenario (26 checks):

  | line | first candidates (label as `detail`) |
  | --- | --- |
  | `/send_message{"session":"` | `work/web` sticky, `work/api` recent, `main` recent, `work/` session |
  | `/send_message{"session":"work/` | `work/` path, `work/web` sticky, `work/api` recent |
  | `/new_session{"id":"work/w` | `work/w` path, `work/web` sticky |
  | `/send_message{"session":"ma` | `ma` path, `main` recent |
  | `...{"model_config":{"model":` | pro-fake sticky, flash-fake recent, then the roster |
  | `...{"workspace":{"cwd":"` | `remote://` another machine's, b sticky, a recent |
  | `/new_session{"id":"m4","config":` | `{}`, the sticky config object, an earlier one |
  | `/set_sticky{"type":"session","value":` | main sticky, work/web recent, work/api recent, work/ |
  | `/set_sticky{"type":"model","value":` | `""`, the entry's own text sticky, `fake/flash-fake` recent |
  | after `del_session work/api` | work/web recent, main recent, work/ (the deleted one is gone) |
  | after `del_sticky session` | work/web recent, main recent, work/ |

- Negative control: the same script with
  `STICKY_COMPLETE_BIN=/c/resource/gongga/target/debug` (main's build before this
  change): exit 1, 17 of 26 checks FAIL -- `/send_message{"session":"` answered
  `work/` and `main`, both as `session`; a model leaf answered `flash-fake`,
  `pro-fake`, both as `model`; `config` its `{}` alone; `set_sticky`'s value its
  `""` alone.
- `handoff_selftest.sh`, `ship.sh --check`: not applicable (no schema, handoff or
  content change).
- Not run: a ConPTY frame. The pipe's `complete` intent calls the same
  `Window::complete` the TUI calls, and the TUI draws the list in the order it is
  handed (`next_completion`, `selected: 0`).

## Findings, not fixed

- The window's own catalog carries no model roster (`Window::refresh` passes the
  sessions, the entries and the roots), so a value completed *as* `model` outside the
  `set_sticky` hop lists nothing; `set_sticky`'s own value works because it mirrors
  the `sticky_kinds` path. Pre-existing, a separate change's subject.
- `project_json` cannot read a line whose last member is still being typed, so
  `session_named`/`model_named` see no session on `{"session":"wor`. Pre-existing;
  this change reads the *named type* through `json_place` instead, which is why
  `set_sticky`'s value completes half-typed lines now.
- `set_sticky --type model --value` offers the entry's own text, so an object entry
  appears as a JSON-object string and a flat entry as the word: both are what a
  `set_sticky` would store.
