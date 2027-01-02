
CREATE TABLE IF NOT EXISTS sessions (
    id         INTEGER PRIMARY KEY,
    -- The provider's per-conversation affinity key. Stable for this row and copied
    -- to its clones, so a clone can reuse the prefix its source already warmed.
    session_key TEXT NOT NULL,
    name       TEXT NOT NULL UNIQUE,
    status     TEXT NOT NULL DEFAULT 'idle',
    -- The model this session runs on, `provider/model_name`. Not the model's own
    -- name: a name alone does not say who serves it.
    model      TEXT NOT NULL,
    -- The name a row was created with, before `model` carried the provider too.
    -- Only a row that predates that spelling reads it; nothing writes it now.
    model_name TEXT,
    cwd        TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    -- Per-session overrides given by `set_session`. NULL means "the server's
    -- configuration", so a session that never asked is indistinguishable from
    -- one created before these columns existed. `model` holds the whole model,
    -- `provider/model_name`; `model_name` above is the row's own name for it.
    context_limit INTEGER,
    -- How hard the model should think, in the roster's spelling. NULL means the
    -- model's own default, which is what a session that never asked should get.
    thinking_effort TEXT,
    -- Input tokens the provider reported for the last request this session
    -- made. Not an estimate: it is the number the provider billed, which is the
    -- only honest answer to "how full is the context". Surviving a restart is
    -- the point -- the first request of the next run needs a size to compare
    -- against, and no amount of character counting would give a better one.
    context_tokens INTEGER NOT NULL DEFAULT 0,
    -- Complete tape positions, including spans hidden by the memory view.
    tape_tokens INTEGER,
    -- Incremented by the reset trigger, so a notice queued for an older transcript
    -- stays obsolete even when the in-flight request writes its old usage back.
    context_generation INTEGER NOT NULL DEFAULT 0,
    -- What of that the provider served from its prefix cache: SPEC's
    -- `cached (in n%, latest)` is a share of the same number. NULL is a provider
    -- that does not report it, which is not the same as nothing cached.
    cached_tokens INTEGER,
    -- Output tokens per second, and milliseconds to the first token, of the last
    -- completed request: SPEC's `tps (latest)` and `ttft (latest)`, kept beside the
    -- context so a window attached now has the numbers without replaying a turn.
    tps REAL,
    ttft_ms INTEGER,
    -- The endpoint this session's shells run on, as a named remote from the
    -- server's config. NULL is this machine, and it is fixed once the session has run.
    remote TEXT,
    -- The branch and worktree this session was born in, by name. NULL is a session
    -- that made none, and it is fixed for the life of the row: the worktree comes
    -- and goes with the session that asked for it. See `docs/notes/server-worktree.md`.
    worktree TEXT,
    -- What that worktree holds, as the repository saw it when its turn last ended:
    -- NULL until something asked. `merged` is its branch reachable from the main line,
    -- `changed` is anything the main line does not have. See `docs/notes/server-worktree.md`.
    worktree_merged INTEGER,
    worktree_changed INTEGER,
    -- The last row of this session a monitor turn was given. A turn writes its
    -- user row before it starts, so `[index]` only grows: this column is the whole
    -- record of "this failure has been reported", and it survives a restart.
    monitor_index INTEGER NOT NULL DEFAULT 0,
    -- The tier every request of this session sends, in the roster's spelling.
    -- NULL picks the shortest tier the roster declares, so a row written before
    -- this column existed reads what a session that never asked reads.
    cache_tier TEXT,
    -- Whether a periodic time notice keeps this session's prefix warm. Off by
    -- default: a session that never asked starts no timer of its own.
    cache_keepalive INTEGER NOT NULL DEFAULT 0,
    -- Whether this session may control harness resources outside its own namespace.
    -- True preserves the operator default; false confines session/channel/goal control
    -- to the session's own path and descendants.
    harness_control INTEGER NOT NULL DEFAULT 1,
    -- Which permission mode this session's programs run under, in the mode's own spelling
    -- (`all`, `read`). NULL is `all`, so a row written before this column existed
    -- reads what a session that never asked reads.
    -- See `docs/notes/server-explore.md`.
    mode TEXT,
    -- Whether the server asks this session to fold its own context, and how far its
    -- context may grow between checkpoints. NULL follows the home's `[agent]`
    -- setting: the switch is a session's own, the default is the file's, and a
    -- session that never asked reads the file.
    live_compact INTEGER,
    live_compact_interval_tokens INTEGER,
    live_compact_mode TEXT,
    live_compact_origin_index INTEGER,
    live_compact_baseline_tokens INTEGER,
    live_compact_interval_effective INTEGER,
    -- Whether this session's head carries the one-shot meta plan. NULL follows the
    -- home's `[agent] prefix_cache_plan`; read once, when the head is stamped.
    prefix_cache_plan INTEGER,
    -- When this session's last turn ended, and nothing else. NULL is a session
    -- that has not finished a turn yet, which the list orders by `created_at`.
    -- Its own column rather than `updated_at`, which a tuning change rewrites:
    -- the list is ordered by this, so writing it anywhere else would move a row
    -- for a reason the operator did not give.
    ended_at INTEGER,
    -- SPEC's canceled flag: `cancel` cut this session's turn, and the next start
    -- continues it. Raised by `cancel` on a session that was running and not
    -- inside `wait`, cleared by the start that claims the turn. Its own column
    -- because a flag in the process is a flag a stop cannot leave behind, and a
    -- pending row is not the same fact: a turn can owe work with no row to say so.
    canceled INTEGER NOT NULL DEFAULT 0,
    -- SPEC's waiting flag, with the time it was waiting for: a stop that finds a
    -- session inside `wait` does not continue it at once, it continues that wait
    -- for the time that was left. Epoch milliseconds, NULL for a session that is
    -- not waiting. The same reason `canceled` is a column: a stop ends the
    -- process, and a deadline only it knew would be a wait nobody resumes.
    waiting_until INTEGER,
    -- SPEC's Dreaming: the session this row is a disposable dream of, by id.
    -- NULL is an ordinary session. No foreign key: a dream goes through the
    -- delete machinery, which ends its channels and subscriptions too, and a
    -- source's delete discards its dreams the same way.
    -- See `docs/notes/server-dream.md`.
    dream_of INTEGER,
    -- The checkpoint generation this row's dreaming concerns: on a source, the
    -- generation its last dream was spawned for; on a dream, the generation it
    -- was spawned for. NULL is a row that has never dreamed.
    dreamed_checkpoint_id INTEGER,
    -- When a heartbeat prompted this session to hand off. Non-NULL mutes every
    -- later heartbeat until a genuine user prompt arrives. Only `send_message`
    -- from a client clears it: the handoff's own note arrives from a tool.
    keepalive_handoff_at INTEGER,
    -- The session this row is an archive of, by id: its transcript, copied row for
    -- row by the `handoff` skill. NULL is an ordinary session. An archive is told its
    -- size and never asked to hand off -- it holds the transcript, so a hand-off of it
    -- writes a second copy of the same size instead of making anything smaller.
    mentor_of INTEGER,
    -- The longest this session has ever waited for a provider's answer to begin,
    -- in milliseconds: NULL until an attempt has measured one. The next request
    -- allows twice this, so a session that once needed 181 seconds is not cut off
    -- at 180 again. A timeout counts, as the wait it lasted -- that is what makes
    -- the ladder climb. Cleared when the session changes model, whose latency is a
    -- different fact. See `docs/notes/server-llm.md`.
    answer_headers_ms INTEGER,
    -- The fields skills declare on this session's `SessionConfig`, one JSON object
    -- keyed by field name; NULL is a session that holds none. A skill adding a field
    -- needs no migration, because its name is the key. See
    -- `docs/notes/server-session-config.md`.
    extensions TEXT,
    -- The skills this session imported by `import_skill`, one JSON array of
    -- {name, path} objects; NULL is a session that imported none. The session layer
    -- of the skill walk: an import shadows an installed name in this session only,
    -- and the row is published whole in the session's `state`, so a client reads it
    -- without a second event. See `docs/notes/server-tools-skill.md`.
    skills TEXT,
    -- When a client last watched this session, in epoch milliseconds: a watch counts
    -- as activity, so the archive clock reads this beside `ended_at`. NULL is a
    -- session nobody watched since the column existed.
    active_at INTEGER
);
CREATE INDEX IF NOT EXISTS sessions_by_status ON sessions(status);

-- One model step and whether its transcript is complete. A step is named by its row
-- id and nothing else: `turn` restarts with the server and `step` with each turn, so
-- neither names one step across runs. The rows a step wrote carry both, in
-- `messages.turn` and `messages.step`; a crash leaves the newest row incomplete.
CREATE TABLE IF NOT EXISTS steps (
    id         INTEGER PRIMARY KEY,
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn       INTEGER NOT NULL,
    step       INTEGER NOT NULL,
    end_index    INTEGER,
    completed  INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1)),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS steps_by_session ON steps(session_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS steps_one_incomplete
    ON steps(session_id) WHERE completed = 0;

-- SPEC's Goal: the standing instruction a session keeps answering. One row per
-- session, so the table's primary key is the session and a second `set_goal` is an
-- update of the same goal rather than a second one. No foreign key: `del_session`
-- drops the row in its own transaction, with the rows keyed by the session's name.
-- See `docs/notes/server-goal.md`.
CREATE TABLE IF NOT EXISTS goals (
    session_id INTEGER PRIMARY KEY,
    prompt     TEXT NOT NULL,
    state      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- A session's rows can still be deleted -- by the agent, from a shell, through the
-- `handoff` skill, and only after the whole transcript has been copied into a mentor
-- session and the copy checked row for row. The server's own hands stay off the
-- transcript.
CREATE TABLE IF NOT EXISTS messages (
    id         INTEGER PRIMARY KEY,
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    [index]        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    -- The entry as the LLM API takes it: one standard Responses input item, sent verbatim.
    -- NULL is the marker for a row no request is built from -- a notice, an error,
    -- the prompt in force, an item whose binary payload was gone before it could be replayed.
    content    TEXT,
    -- What the reader needs: the payload as it was written, never sent.
    display    TEXT NOT NULL,
    -- The tool this row calls or answers, so a request can pair them without
    -- opening the item's bytes. NULL for every other kind of row.
    call_id    TEXT,
    -- Which turn and step wrote this row, so a step is a range and not a walk.
    -- NULL for a row that stands in no step: the prompt in force, a notice, and
    -- the user's line, which opens a turn before the turn has a number.
    turn       INTEGER,
    step       INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_by_session ON messages(session_id, [index]);
-- SPEC's history outline key marks: one row per marked transcript row of a session.
-- The row is append-only, so a mark names the same answer across restarts, and the
-- marks are server state, shared by every client of the server.
-- See `docs/notes/history-outline.md`.
CREATE TABLE IF NOT EXISTS outline_marks (
    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    [index]    INTEGER NOT NULL,
    PRIMARY KEY (session_id, [index])
);
-- SPEC's path marks: one row per marked path. A mark names a path in the session
-- namespace and never a session's own column, so marking `work` holds every session
-- under it and the path need not name a session at all. Server state: the archive
-- sweep and every client read the same set, and a session's pin is derived from it.
-- See `docs/notes/server-archive.md`.
CREATE TABLE IF NOT EXISTS path_marks (
    path TEXT NOT NULL PRIMARY KEY
);
-- A call and its answer are paired by their number, and a start asks that of every
-- call in every session: without this the question is a scan of the session per
-- call, which is minutes of a large home's start. See `docs/notes/server-store.md`.
CREATE INDEX IF NOT EXISTS messages_by_call ON messages(session_id, call_id, kind);
CREATE INDEX IF NOT EXISTS messages_by_step ON messages(session_id, turn, step);
CREATE INDEX IF NOT EXISTS messages_by_latest_step
    ON messages(session_id, [index], turn, step)
   WHERE turn IS NOT NULL AND step IS NOT NULL;

CREATE TABLE IF NOT EXISTS tool_calls (
    id          INTEGER PRIMARY KEY,
    session_id  INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    call_id     TEXT NOT NULL,
    name        TEXT NOT NULL,
    arguments   TEXT NOT NULL,
    output      TEXT,
    status      TEXT NOT NULL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX IF NOT EXISTS tool_calls_by_call ON tool_calls(session_id, call_id);

CREATE TABLE IF NOT EXISTS events (
    id         INTEGER PRIMARY KEY,
    session_id INTEGER,
    [index]        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS events_by_session ON events(session_id, [index]);
-- Monitor sweeps ask either for one kind after a cursor or for one session's latest
-- event of a kind. Both answers are [index] seeks, not scans of the event log.
CREATE INDEX IF NOT EXISTS events_by_kind_id ON events(kind, id);
CREATE INDEX IF NOT EXISTS events_by_session_kind_id ON events(session_id, kind, id);

-- What a kind of monitor has already been handed. A table of its own because the
-- two kinds count different things -- a transcript's row for one, the event log's
-- id for the other -- and neither belongs in a column named after a session.
-- See `docs/notes/server-monitor.md`.
CREATE TABLE IF NOT EXISTS monitor_state (
    kind  TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);

-- What a stream has said so far, while it is saying it. Not the transcript: a row
-- here is rewritten as chunks arrive and deleted when the finished item is appended,
-- which is how half a message survives a process that is killed mid-stream. At the
-- next start every draft becomes a row marked `interrupted`, so the reader keeps what
-- it saw and the transcript keeps what it was sent. See `docs/notes/server-store.md`.
CREATE TABLE IF NOT EXISTS drafts (
    session_id INTEGER NOT NULL,
    item_id    TEXT NOT NULL,
    -- The turn and the request within it that streamed this item. A provider reuses an
    -- id, so the id alone would be one row for two items -- and the second item would
    -- inherit the first's number, and the block drawn under it.
    turn       INTEGER NOT NULL,
    step       INTEGER NOT NULL DEFAULT 0,
    -- The transcript row this item is written as, reserved when its stream began: a
    -- reader keys the block by it, and the row that settles the item takes the same
    -- number. 0 is a draft written before numbers were reserved.
    [index]        INTEGER NOT NULL DEFAULT 0,
    part       TEXT NOT NULL,
    text       TEXT NOT NULL,
    -- The provider's own summary of the thought, when it streamed one: a different
    -- field of the same item, never merged into `text`.
    summary    TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, item_id, turn, step)
);

-- Work that was in flight when the process stopped. `cancel` leaves these rows
-- in place on purpose, and the next start replays them.
CREATE TABLE IF NOT EXISTS pending_tasks (
    id         INTEGER PRIMARY KEY,
    session    TEXT NOT NULL,
    kind       TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pending_by_session ON pending_tasks(session);

-- Processes started with `bash --detached`. They outlive the shell, the
-- session and a `cancel`, so this table is how the next run finds what a cancel
-- let go: a server that ends any other way takes its jobs with it, and the rows
-- it left name processes that are gone.
CREATE TABLE IF NOT EXISTS detached_jobs (
    id         INTEGER PRIMARY KEY,
    session    TEXT NOT NULL,
    name       TEXT NOT NULL DEFAULT '',
    shell      TEXT NOT NULL,
    job        INTEGER NOT NULL,
    pid        INTEGER NOT NULL,
    cmd        TEXT NOT NULL,
    log        TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    -- Whether the session has been told this job ended. Exactly one notice per job,
    -- across restarts: the watcher sets it, and adoption reads it.
    noticed    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS detached_by_session ON detached_jobs(session);

-- A tool call that did not wait for its answer used to be a row here. The two 
-- arguments that made one (`background`, `timeout_ms`) are gone: a call that does
-- not wait is a channel, read later. A table an older build wrote is dropped.
DROP TABLE IF EXISTS tool_jobs;

-- What the prefix cache has learnt about the order things are emitted in, one row per
-- owner -- the unit whose requests share bytes, which is a session's directory. Not one
-- per caller and not one per session: two sessions of one directory must plan from the
-- same orderings or their heads differ. See `docs/notes/server-prefix-cache.md`.
-- What a request of a model was measured at: characters written against the tokens
-- the provider counted. The ratio is the only honest way to cost an item.
CREATE TABLE IF NOT EXISTS token_ratio (
    model  TEXT PRIMARY KEY,
    chars  INTEGER NOT NULL,
    tokens INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS prefix_layout (
    owner  TEXT PRIMARY KEY,
    layout TEXT NOT NULL
);

-- What a session asked to be told about: a named pattern over the event
-- stream, who hears about a match, and what runs when it fires. `persistent`
-- decides whether a subscription survives its own match. See
-- `docs/notes/server-subscriptions.md`.
CREATE TABLE IF NOT EXISTS subscriptions (
    id         INTEGER PRIMARY KEY,
    session    TEXT NOT NULL,
    name       TEXT NOT NULL DEFAULT '',
    pattern    TEXT NOT NULL,
    persistent INTEGER NOT NULL,
    bash       TEXT,
    cmd        TEXT,
    python     TEXT,
    code       TEXT,
    action     TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS subscriptions_by_session ON subscriptions(session);

-- SPEC's `set_schedule`: commands at an instant, again every `days`, in the
-- session that stated them. `id` is the job's own name -- a path, and the primary key,
-- so a second `set_schedule` with one id is an update of that row. `generation` counts
-- the statements of a job, and a wait fires only if the row still says the number it was
-- armed for. `fire_at` is an epoch instant, not a delay, so a restart re-arms what is
-- left of the wait. See `docs/notes/server-schedule.md`.
CREATE TABLE IF NOT EXISTS schedules (
    id         TEXT PRIMARY KEY,
    session    TEXT NOT NULL,
    generation INTEGER NOT NULL,
    fire_at    INTEGER NOT NULL,
    window_ms  INTEGER,
    days       INTEGER NOT NULL,
    cmds       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS schedules_by_session ON schedules(session);


CREATE TABLE IF NOT EXISTS channels (
    id           INTEGER PRIMARY KEY,
    -- The session holding it; NULL is a channel the harness itself holds.
    session      TEXT,
    path         TEXT NOT NULL,
    program      TEXT NOT NULL,
    remote       TEXT,
    dir          TEXT NOT NULL,
    pid          INTEGER NOT NULL,
    started_at   INTEGER NOT NULL,
    upto         INTEGER NOT NULL DEFAULT 0,
    -- When this channel was last written to: what a call's `time` is measured
    -- from. NULL until the first write, so the program's start stands then.
    wrote_at     INTEGER,
    -- What a caller is waiting for, and whether one is: the marker a call has to
    -- see (`''` for the end alone), or NULL for nobody waiting.
    wait_marker  TEXT,
    -- The marker this channel's last write ended its reply with: SPEC's "sticky
    -- value", so a read that writes nothing still knows where a reply ends.
    until_sentinel TEXT NOT NULL DEFAULT '',
    -- Whether a `cancel` was asked to keep this channel alive. A state, not a
    -- moment: the flag is written by `cancel(keep_alive)`, read by whoever comes
    -- next, and cleared only when the relay is adopted or the channel ends.
    -- Without it a later stop that did not ask -- a window leaving, a signal --
    -- ends what an earlier one kept, and `keep_alive` would mean only "until the
    -- next stop". See `docs/notes/server-channel.md`.
    keep_alive INTEGER NOT NULL DEFAULT 0,
    -- Whether this channel was started detached: it is not this server's to stop.
    -- Read at startup and kept for the channel's life; `stop_every` spares it and
    -- its relay is never armed into the server's life. See `docs/notes/server-channel.md`.
    detached INTEGER NOT NULL DEFAULT 0,
    -- The relay's own pid, which is not the program's: `pid` is what the program
    -- runs as, read from the relay's `status`. A successor that only has `pid`
    -- can see the program is gone but cannot find the relay to adopt, so a kept
    -- channel would be unadoptable. `NULL` is a row written before this column.
    relay_pid INTEGER,
    -- When the relay started, to prove a pid is still the same process. A pid is
    -- only unique until it is recycled, and adoption arms a job that kills on
    -- close, so a recycled pid would make this server's death somebody else's.
    relay_started_at INTEGER,
    start_error TEXT,
    -- Whether this channel survives its first successful `until` match. The value
    -- is read only at startup; later calls inherit it. Timeout and interruption
    -- never end a channel. See `docs/notes/server-channel.md`.
    persistent INTEGER NOT NULL DEFAULT 0,
    -- Whether this channel's stdin has been closed. A non-persistent channel has
    -- one write: the call that writes it ends the stream in the same `in` batch, so
    -- a program reading its program from stdin runs and exits. A later write is
    -- refused here, because the relay has no stdin left to put it in.
    -- See `docs/notes/server-channel.md`.
    input_closed INTEGER NOT NULL DEFAULT 0,
    UNIQUE (session, path)
);

-- The attachments a message named, copied into this home: the row names the copy by
-- id, and the bytes live beside the database. See `docs/notes/server-multimodal.md`.
CREATE TABLE IF NOT EXISTS pictures (
    id         INTEGER PRIMARY KEY,
    path       TEXT NOT NULL,
    media_type TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS pictures_path ON pictures(path);

-- The provider file a copy was uploaded as, and when that file expires. The row a
-- request is built from never holds a provider id: it holds the copy, and the id is
-- looked up here, because a provider deletes its files and a transcript may not.
-- See `docs/notes/server-multimodal.md`.
CREATE TABLE IF NOT EXISTS uploads (
    scope      TEXT NOT NULL,
    copy       INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
    file_id    TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (scope, copy)
);
CREATE INDEX IF NOT EXISTS uploads_by_id ON uploads(file_id);

-- What a skill keeps for itself, under a namespace it names (`skill/<name>`), one
-- row per (namespace, session, key): on a session, or on the instance (`session`
-- ''). `value` is an opaque JSON document and `rev` the counter a conditional write
-- compares; the server owns the envelope and nothing of a skill's schema.
-- See `docs/notes/server-state.md`.
CREATE TABLE IF NOT EXISTS state (
    namespace  TEXT NOT NULL,
    session    TEXT NOT NULL DEFAULT '',
    key        TEXT NOT NULL,
    value      TEXT NOT NULL,
    rev        INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (namespace, session, key)
);

-- A model's habitual argument name, read as the parameter it aliases: one row per
-- (model, tool, parameter), and a second registration overwrites the first. The
-- alias is unique per (model, tool) so one name never points at two parameters,
-- and the command that writes a row refuses an alias that is already a parameter
-- the tool declares -- a shadowed parameter could never be named again.
-- `model` is the model's own id, not a provider or a route's wire name: every
-- route selling one model shares its aliases. See `docs/notes/model-aliases.md`.
CREATE TABLE IF NOT EXISTS model_aliases (
    model     TEXT NOT NULL,
    tool      TEXT NOT NULL,
    parameter TEXT NOT NULL,
    alias     TEXT NOT NULL,
    PRIMARY KEY (model, tool, parameter),
    UNIQUE (model, tool, alias)
);

-- The window's interval is runtime, not state: a window is a thing the client
-- draws, and a restart begins with none. Older copies kept a sync ledger here;
-- nothing reads it now, so it goes with the build that stopped using it.
DROP TABLE IF EXISTS sync;
