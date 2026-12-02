//! Everything durable lives in SQLite.
//! See `docs/notes/server-store.md`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::Context;
use protocol::SessionStatus;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The prose one stretch of requests was built from, stored when it was rendered.
///
/// # Invariant
///
/// What the model was told is in the database rather than a rendering to re-guess:
/// a step sends this row, and `#[serde(default)]` keeps an older row readable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    /// The system instructions this session was sent under, verbatim.
    #[serde(default)]
    pub instructions: String,
    /// The text of the references the first message named, in the order it is sent.
    #[serde(default, alias = "index")]
    pub plan: Option<String>,
    /// The directory's standing rules, apart on their own line: a record for the reader,
    /// still sent inside `plan`.
    #[serde(default)]
    pub agents_md: Option<String>,
    /// The start card: name, build, the first turn's time and cwd. Stamped once.
    #[serde(default)]
    pub tail: Option<String>,
    /// What every call may carry besides its own arguments, introduced once.
    ///
    /// # Invariant
    ///
    /// Only a head whose tool row states no section keeps it here, and a request sends it
    /// where that head wrote it: context is append and cut, so a session already under way
    /// is sent as it was. Every other head stamps the section with its schema.
    #[serde(default)]
    pub parameters: Option<String>,
    /// The spellings `plan` carries, so a mention of one stays literal.
    ///
    /// # Invariant
    ///
    /// `null` reads as empty, not as a broken row: the 6-to-7 migrator split a
    /// version-6 prompt written before these fields existed and copied the missing
    /// keys out as `null`, and `#[serde(default)]` covers only a key that is absent.
    #[serde(default, deserialize_with = "list_or_null")]
    pub rooted: Vec<String>,
    /// Which of `rooted` a message asked for outright, or the rules; not a cached chain's
    /// ancestor. A record, never sent.
    #[serde(default, deserialize_with = "list_or_null", alias = "index_explicit")]
    pub plan_explicit: Vec<String>,
    /// Which of `rooted` came in only as a cached chain's ancestor. A record, never sent.
    #[serde(default, deserialize_with = "list_or_null", alias = "index_cached")]
    pub plan_cached: Vec<String>,
    /// The directory this row's index was read from; the cache owner names it.
    #[serde(default)]
    pub cwd: String,
    /// The model of the first request. A record, like `cwd`, never compared.
    #[serde(default)]
    pub model: Option<String>,
    /// The peer of the first request, when there was one. A record, never compared.
    #[serde(default)]
    pub remote: Option<String>,
}

/// The tool block a session sends, and the facts it was stamped from.
///
/// # Invariant
///
/// A stored row, like [`Prompt`]: what is sent is the context, and the context is
/// append-only, so a request reads this row instead of assembling a tool list. It
/// is written once; the facts below are a record of the first request, never a
/// reason to write again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSet {
    /// The block exactly as it goes on the wire, in this session's face.
    pub tools: serde_json::Value,
    /// What a call may carry besides the arguments its own row lists.
    ///
    /// # Invariant
    ///
    /// Sent as the message right after the block: these words are about tool arguments,
    /// so a reader meets them where the block ends. It is stated here or in the head's
    /// info row, never both, so one section reaches a request exactly once.
    #[serde(default)]
    pub parameters: Option<String>,
    /// The model of the first request: a record, never compared.
    #[serde(default)]
    pub model: Option<String>,
    /// The peer of the first request: a record, never compared.
    #[serde(default)]
    pub remote: Option<String>,
    /// The build that rendered it: a record, never compared.
    #[serde(default)]
    pub build: String,
    /// Which stored change wrote this row: `first`, read by a person only.
    #[serde(default)]
    pub event: String,
}

/// What the model is told about a call that never returned: the
/// `interrupted_call` template.
pub fn interrupted_call() -> String {
    crate::prompts::harness_wrap(
        crate::prompts::shared()
            .text("interrupted_call")
            .unwrap_or_default(),
    )
}

/// Every table before `channels`: the schema is assembled around that one, which a
/// migration needs on its own.
const BEFORE_CHANNELS: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id         INTEGER PRIMARY KEY,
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
    -- user row before it starts, so `seq` only grows: this column is the whole
    -- record of "this failure has been reported", and it survives a restart.
    monitor_seq INTEGER NOT NULL DEFAULT 0,
    -- The tier every request of this session sends, in the roster's spelling.
    -- NULL picks the shortest tier the roster declares, so a row written before
    -- this column existed reads what a session that never asked reads.
    cache_tier TEXT,
    -- Whether a periodic time notice keeps this session's prefix warm. Off by
    -- default: a session that never asked starts no timer of its own.
    cache_keepalive INTEGER NOT NULL DEFAULT 0,
    -- What this session is for, in `explore`'s spelling. NULL is `work`, so a row
    -- written before this column existed reads what a session that never asked
    -- reads. See `docs/notes/server-explore.md`.
    mode TEXT,
    -- Whether the server asks this session to fold its own context, and how far its
    -- context may grow between checkpoints. NULL follows the home's `[agent]`
    -- setting: the switch is a session's own, the default is the file's, and a
    -- session that never asked reads the file.
    live_compact INTEGER,
    live_compact_interval_tokens INTEGER,
    live_compact_mode TEXT,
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
    answer_headers_ms INTEGER
);
CREATE INDEX IF NOT EXISTS sessions_by_status ON sessions(status);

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
    seq        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    -- The entry as the LLM API takes it: one standard Responses input item, sent verbatim.
    -- NULL is the marker for a row no request is built from -- a notice, the prompt in force,
    -- an item whose binary payload was gone before it could be replayed.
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
CREATE INDEX IF NOT EXISTS messages_by_session ON messages(session_id, seq);
-- A call and its answer are paired by their number, and a start asks that of every
-- call in every session: without this the question is a scan of the session per
-- call, which is minutes of a large home's start. See `docs/notes/server-store.md`.
CREATE INDEX IF NOT EXISTS messages_by_call ON messages(session_id, call_id, kind);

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
    seq        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS events_by_session ON events(session_id, seq);
-- Monitor sweeps ask either for one kind after a cursor or for one session's latest
-- event of a kind. Both answers are index seeks, not scans of the event log.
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
    seq        INTEGER NOT NULL DEFAULT 0,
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
    days       INTEGER NOT NULL,
    cmds       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS schedules_by_session ON schedules(session);

"#;

/// The channels table alone, so a migration can rebuild it from one statement.
const CHANNELS: &str = r#"CREATE TABLE IF NOT EXISTS channels (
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
    UNIQUE (session, path)
);"#;

/// Every table after `channels`.
const AFTER_CHANNELS: &str = r#"
-- The pictures a message named, copied into this home: the row names the copy by
-- id, and the bytes live beside the database. See `docs/notes/server-pictures.md`.
CREATE TABLE IF NOT EXISTS pictures (
    id         INTEGER PRIMARY KEY,
    path       TEXT NOT NULL,
    media_type TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS pictures_path ON pictures(path);

-- The provider file a copy was uploaded as, and when that file expires. The row a
-- request is built from never holds a provider id: it holds the copy, and the id is
-- looked up here, because a provider deletes its files and a transcript may not.
-- See `docs/notes/server-pictures.md`.
CREATE TABLE IF NOT EXISTS uploads (
    scope      TEXT NOT NULL,
    copy       INTEGER NOT NULL REFERENCES pictures(id) ON DELETE CASCADE,
    file_id    TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (scope, copy)
);
CREATE INDEX IF NOT EXISTS uploads_by_id ON uploads(file_id);
"#;

/// The Rust store schema revision, independent of the home's Python migrator version.
///
/// # Invariant
///
/// A change to the schema or to a historical row repair bumps this number. An open at
/// the same revision runs neither the schema batch nor the migration pass; the repair
/// of calls and drafts left by a killed harness runs separately before every serve.
const STORE_SCHEMA_VERSION: u32 = 2;

/// The whole schema, with `channels` between the tables it has always stood between.
fn schema() -> &'static str {
    static WHOLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    WHOLE.get_or_init(|| format!("{BEFORE_CHANNELS}\n{CHANNELS}\n{AFTER_CHANNELS}"))
}

/// What a character costs when nothing has been measured; see `docs/notes/server-store.md`.
pub const CHARS_PER_TOKEN: f64 = 4.0;

/// The head occupies seqs `1..=HEAD_SLOTS` (instructions, tools, agents_md, index,
/// info); ordinary rows start after them.
pub const HEAD_SLOTS: i64 = 5;

#[derive(Debug, Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    /// Where the database is, so a request can open its own read-only view of it.
    path: PathBuf,
}

/// Reads a list field whose stored value may be an explicit `null`.
///
/// # Invariant
///
/// `null` and an absent key mean the same thing here -- nothing recorded -- because
/// `#[serde(default)]` alone refuses the first spelling and a row written that way
/// then reads as no row at all. See [`Prompt`].
fn list_or_null<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Whether `table` already has `column`, and adds it when it does not.
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    ddl: &str,
) -> rusqlite::Result<()> {
    if !has_column(conn, table, column) {
        conn.execute(ddl, [])?;
    }
    Ok(())
}

/// Removes a column a setting left behind, and says nothing if it cannot.
///
/// # Invariant
///
/// A setting that is gone takes its column with it; a build that cannot drop one
/// leaves an unused column behind rather than refusing to start.
fn drop_column_if_present(conn: &Connection, table: &str, column: &str) {
    if has_column(conn, table, column) {
        let _ = conn.execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), []);
    }
}

/// Gives a row written before `ended_at` existed the turn end it already had.
///
/// # Invariant
///
/// Only a session that has rows and no stamp: the last row of a transcript is
/// written by the last turn, so its time is when that turn ended, while a
/// session with no rows never ended one and keeps `NULL`. Safe at every start,
/// which is what makes a home an older build wrote right again.
/// See `docs/notes/server-store.md`.
fn backfill_ended_at(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions
            SET ended_at = (SELECT MAX(m.created_at) FROM messages m
                             WHERE m.session_id = sessions.id)
          WHERE ended_at IS NULL
            AND EXISTS (SELECT 1 FROM messages m WHERE m.session_id = sessions.id)",
        [],
    )?;
    Ok(())
}

/// Whether `table` already answers a select on `column`.
fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    conn.prepare(&format!("SELECT {column} FROM {table} LIMIT 1"))
        .is_ok()
}

/// Whether `column` is part of `table`'s primary key.
///
/// # Invariant
///
/// A draft's key is what makes two items two items, and a `CREATE TABLE IF NOT EXISTS`
/// cannot widen one: the table is rebuilt when this says the key is the old shape.
fn is_key_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(row.get::<_, i64>(5)? > 0);
        }
    }
    Ok(false)
}

/// Whether `channels.session` is still `NOT NULL`: only that constraint changes.
fn channel_session_refuses_null(conn: &Connection) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare("PRAGMA table_info(channels)")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == "session" {
            return Ok(row.get::<_, i64>(3)? != 0);
        }
    }
    Ok(false)
}

/// The columns a table has, in the order it grew them.
fn columns_of(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get(1))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
}

/// Gives `channels.session` its `NULL`: a channel the harness itself holds.
///
/// # Invariant
///
/// The whole act is one transaction: the old table keeps every value, in the order it
/// grew its columns, including one an intermediate build added.
fn widen_channel_session(conn: &Connection) -> anyhow::Result<()> {
    if !channel_session_refuses_null(conn)? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let held = CHANNELS.replace("IF NOT EXISTS channels", "IF NOT EXISTS channels_held");
    tx.execute_batch(&held)?;
    let wanted: std::collections::HashSet<String> =
        columns_of(&tx, "channels_held")?.into_iter().collect();
    let common: Vec<String> = columns_of(&tx, "channels")?
        .into_iter()
        .filter(|column| wanted.contains(column))
        .collect();
    let names = common.join(", ");
    tx.execute(
        &format!("INSERT INTO channels_held ({names}) SELECT {names} FROM channels"),
        [],
    )?;
    tx.execute_batch("DROP TABLE channels; ALTER TABLE channels_held RENAME TO channels;")?;
    tx.commit()?;
    Ok(())
}

/// Brings an older store schema forward.
///
/// # Invariant
///
/// Called only when `PRAGMA user_version` is behind [`STORE_SCHEMA_VERSION`]. Every
/// step is idempotent because a process killed before the version is written retries
/// the whole pass on its next start.
fn migrate(conn: &Connection) -> anyhow::Result<()> {
    // A draft reserves the row its item becomes; every append below counts them.
    add_column_if_missing(
        conn,
        "drafts",
        "seq",
        "ALTER TABLE drafts ADD COLUMN seq INTEGER NOT NULL DEFAULT 0",
    )?;
    // A draft is one item, not one id: a provider reuses an id across turns.
    add_column_if_missing(
        conn,
        "drafts",
        "step",
        "ALTER TABLE drafts ADD COLUMN step INTEGER NOT NULL DEFAULT 0",
    )?;
    if !is_key_column(conn, "drafts", "turn")? {
        conn.execute_batch(
            "CREATE TABLE drafts_by_item (
                 session_id INTEGER NOT NULL,
                 item_id    TEXT NOT NULL,
                 turn       INTEGER NOT NULL,
                 step       INTEGER NOT NULL DEFAULT 0,
                 seq        INTEGER NOT NULL DEFAULT 0,
                 part       TEXT NOT NULL,
                 text       TEXT NOT NULL,
                 summary    TEXT NOT NULL DEFAULT '',
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (session_id, item_id, turn, step)
             );
             INSERT INTO drafts_by_item
                 (session_id, item_id, turn, step, seq, part, text, summary, updated_at)
                 SELECT session_id, item_id, turn, step, seq, part, text, summary, updated_at
                   FROM drafts;
             DROP TABLE drafts;
             ALTER TABLE drafts_by_item RENAME TO drafts;",
        )?;
    }
    // Renamed twice as the words settled: `llm` -> the model, `model` -> `model_name`.
    if has_column(conn, "sessions", "llm") && !has_column(conn, "sessions", "provider") {
        conn.execute("ALTER TABLE sessions RENAME COLUMN llm TO provider", [])?;
    }
    // A layout belongs to the bytes, not a session: its owner is a directory now.
    if has_column(conn, "prefix_layout", "session") && !has_column(conn, "prefix_layout", "owner") {
        conn.execute(
            "ALTER TABLE prefix_layout RENAME COLUMN session TO owner",
            [],
        )?;
    }
    // `cancel`'s flag, under the name of the verb that owns it.
    if has_column(conn, "sessions", "interrupted") && !has_column(conn, "sessions", "canceled") {
        conn.execute(
            "ALTER TABLE sessions RENAME COLUMN interrupted TO canceled",
            [],
        )?;
    }
    if has_column(conn, "sessions", "model") && !has_column(conn, "sessions", "model_name") {
        conn.execute("ALTER TABLE sessions RENAME COLUMN model TO model_name", [])?;
    }
    // No reader left: a monitor is an ordinary session, so nothing counts the
    // models one was switched through.
    if has_column(conn, "sessions", "monitor_attempts") {
        conn.execute("ALTER TABLE sessions DROP COLUMN monitor_attempts", [])?;
    }
    if has_column(conn, "sessions", "provider") && !has_column(conn, "sessions", "model") {
        conn.execute("ALTER TABLE sessions RENAME COLUMN provider TO model", [])?;
    }
    for (column, ddl) in [
        ("model", "ALTER TABLE sessions ADD COLUMN model TEXT"),
        (
            "model_name",
            "ALTER TABLE sessions ADD COLUMN model_name TEXT",
        ),
        (
            "context_limit",
            "ALTER TABLE sessions ADD COLUMN context_limit INTEGER",
        ),
        (
            "context_tokens",
            "ALTER TABLE sessions ADD COLUMN context_tokens INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "tape_tokens",
            "ALTER TABLE sessions ADD COLUMN tape_tokens INTEGER",
        ),
        (
            "context_generation",
            "ALTER TABLE sessions ADD COLUMN context_generation INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "thinking_effort",
            "ALTER TABLE sessions ADD COLUMN thinking_effort TEXT",
        ),
        (
            "cached_tokens",
            "ALTER TABLE sessions ADD COLUMN cached_tokens INTEGER",
        ),
        ("tps", "ALTER TABLE sessions ADD COLUMN tps REAL"),
        ("remote", "ALTER TABLE sessions ADD COLUMN remote TEXT"),
        ("worktree", "ALTER TABLE sessions ADD COLUMN worktree TEXT"),
        (
            "worktree_merged",
            "ALTER TABLE sessions ADD COLUMN worktree_merged INTEGER",
        ),
        (
            "worktree_changed",
            "ALTER TABLE sessions ADD COLUMN worktree_changed INTEGER",
        ),
        ("ttft_ms", "ALTER TABLE sessions ADD COLUMN ttft_ms INTEGER"),
        (
            "monitor_seq",
            "ALTER TABLE sessions ADD COLUMN monitor_seq INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "cache_tier",
            "ALTER TABLE sessions ADD COLUMN cache_tier TEXT",
        ),
        (
            "cache_keepalive",
            "ALTER TABLE sessions ADD COLUMN cache_keepalive INTEGER NOT NULL DEFAULT 0",
        ),
        ("mode", "ALTER TABLE sessions ADD COLUMN mode TEXT"),
        (
            "live_compact",
            "ALTER TABLE sessions ADD COLUMN live_compact INTEGER",
        ),
        (
            "live_compact_interval_tokens",
            "ALTER TABLE sessions ADD COLUMN live_compact_interval_tokens INTEGER",
        ),
        (
            "live_compact_mode",
            "ALTER TABLE sessions ADD COLUMN live_compact_mode TEXT",
        ),
        (
            "prefix_cache_plan",
            "ALTER TABLE sessions ADD COLUMN prefix_cache_plan INTEGER",
        ),
        (
            "dream_of",
            "ALTER TABLE sessions ADD COLUMN dream_of INTEGER",
        ),
        (
            "dreamed_checkpoint_id",
            "ALTER TABLE sessions ADD COLUMN dreamed_checkpoint_id INTEGER",
        ),
        (
            "keepalive_handoff_at",
            "ALTER TABLE sessions ADD COLUMN keepalive_handoff_at INTEGER",
        ),
        (
            "mentor_of",
            "ALTER TABLE sessions ADD COLUMN mentor_of INTEGER",
        ),
        (
            "answer_headers_ms",
            "ALTER TABLE sessions ADD COLUMN answer_headers_ms INTEGER",
        ),
    ] {
        add_column_if_missing(conn, "sessions", column, ddl)?;
    }
    // The count this home used to keep is gone: the provider's window is the limit.
    drop_column_if_present(conn, "sessions", "memory_max_unmasked_blocks");
    // Rebuild before the column steps below, so a column the base statement omits is
    // added again afterwards.
    widen_channel_session(conn)?;
    // A channel says when a caller waits on it, and for what.
    add_column_if_missing(
        conn,
        "channels",
        "wait_marker",
        "ALTER TABLE channels ADD COLUMN wait_marker TEXT",
    )?;
    // A channel says when a caller waits on it, and for what.
    add_column_if_missing(
        conn,
        "channels",
        "wait_marker",
        "ALTER TABLE channels ADD COLUMN wait_marker TEXT",
    )?;
    // A channel a `cancel` was asked to keep alive: a state on the row, so the next stop
    // can tell it apart.
    add_column_if_missing(
        conn,
        "channels",
        "detached",
        "ALTER TABLE channels ADD COLUMN detached INTEGER NOT NULL DEFAULT 0",
    )?;
    // The relay's own pid and start: `pid` alone cannot find a relay to adopt.
    add_column_if_missing(
        conn,
        "channels",
        "relay_pid",
        "ALTER TABLE channels ADD COLUMN relay_pid INTEGER",
    )?;
    add_column_if_missing(
        conn,
        "channels",
        "relay_started_at",
        "ALTER TABLE channels ADD COLUMN relay_started_at INTEGER",
    )?;
    add_column_if_missing(
        conn,
        "sessions",
        "ended_at",
        "ALTER TABLE sessions ADD COLUMN ended_at INTEGER",
    )?;
    add_column_if_missing(
        conn,
        "sessions",
        "canceled",
        "ALTER TABLE sessions ADD COLUMN canceled INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(
        conn,
        "sessions",
        "waiting_until",
        "ALTER TABLE sessions ADD COLUMN waiting_until INTEGER",
    )?;
    backfill_ended_at(conn)?;
    settle_handover(conn)?;
    // An old row needs a name before it can be listed or deleted.
    add_column_if_missing(
        conn,
        "detached_jobs",
        "name",
        "ALTER TABLE detached_jobs ADD COLUMN name TEXT NOT NULL DEFAULT ''",
    )?;
    add_column_if_missing(
        conn,
        "detached_jobs",
        "noticed",
        "ALTER TABLE detached_jobs ADD COLUMN noticed INTEGER NOT NULL DEFAULT 0",
    )?;
    // A draft keeps the two texts apart, so a cut stream can still be sent back.
    add_column_if_missing(
        conn,
        "drafts",
        "summary",
        "ALTER TABLE drafts ADD COLUMN summary TEXT NOT NULL DEFAULT ''",
    )?;
    conn.execute(
        "UPDATE detached_jobs SET name = shell || '-' || job WHERE name = ''",
        [],
    )?;
    // The table `detached` calls were copied into is gone: drop the source too.
    if has_column(conn, "detached_calls", "call_id") {
        conn.execute_batch("DROP TABLE detached_calls;")?;
    }
    add_column_if_missing(
        conn,
        "messages",
        "call_id",
        "ALTER TABLE messages ADD COLUMN call_id TEXT",
    )?;
    // A row's step was only in its payload; as columns it is a range read.
    if !has_column(conn, "messages", "step") {
        let answered = seal_calls(conn)?;
        if answered > 0 {
            tracing::info!(answered, "answered the calls a transcript ended inside");
        }
        conn.execute("ALTER TABLE messages ADD COLUMN turn INTEGER", [])?;
        conn.execute("ALTER TABLE messages ADD COLUMN step INTEGER", [])?;
        backfill_steps(conn)?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_by_step ON messages(session_id, turn, step)",
    )?;
    // Repair probes each session's newest step by seq. This partial
    // covering index keeps that probe off message payloads.
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_by_latest_step\n           ON messages(session_id, seq, turn, step)\n          WHERE turn IS NOT NULL AND step IS NOT NULL",
    )?;
    add_column_if_missing(
        conn,
        "channels",
        "wrote_at",
        "ALTER TABLE channels ADD COLUMN wrote_at INTEGER",
    )?;
    add_column_if_missing(
        conn,
        "channels",
        "until_sentinel",
        "ALTER TABLE channels ADD COLUMN until_sentinel TEXT NOT NULL DEFAULT ''",
    )?;
    // A peer's start runs after its row exists, so a failed start has somewhere to say why.
    add_column_if_missing(
        conn,
        "channels",
        "start_error",
        "ALTER TABLE channels ADD COLUMN start_error TEXT",
    )?;
    // An older build's ended rows held names for nothing: swept, then their columns go.
    if has_column(conn, "channels", "ended_at") {
        let corpses = conn.execute("DELETE FROM channels WHERE ended_at IS NOT NULL", [])?;
        if corpses > 0 {
            tracing::info!(
                corpses,
                "released the names of channels whose program had ended"
            );
        }
        conn.execute("ALTER TABLE channels DROP COLUMN ended_at", [])?;
    }
    if has_column(conn, "channels", "exit") {
        conn.execute("ALTER TABLE channels DROP COLUMN exit", [])?;
    }
    add_column_if_missing(
        conn,
        "subscriptions",
        "name",
        "ALTER TABLE subscriptions ADD COLUMN name TEXT NOT NULL DEFAULT ''",
    )?;
    for (column, ddl) in [
        ("bash", "ALTER TABLE subscriptions ADD COLUMN bash TEXT"),
        ("cmd", "ALTER TABLE subscriptions ADD COLUMN cmd TEXT"),
        ("python", "ALTER TABLE subscriptions ADD COLUMN python TEXT"),
        ("code", "ALTER TABLE subscriptions ADD COLUMN code TEXT"),
        ("action", "ALTER TABLE subscriptions ADD COLUMN action TEXT"),
    ] {
        add_column_if_missing(conn, "subscriptions", column, ddl)?;
    }
    backfill_wire_items(conn)?;
    repair_reasoning_items(conn)?;
    crate::live_compact::migrate(conn)?;
    crate::memory::migrate(conn)?;
    conn.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS session_context_reset
         AFTER UPDATE OF context_tokens ON sessions
         WHEN NEW.context_tokens = 0 AND OLD.context_tokens <> 0
         BEGIN
             UPDATE sessions
             SET context_generation = context_generation + 1
             WHERE id = NEW.id;
         END;

         CREATE TRIGGER IF NOT EXISTS context_no_update
         BEFORE UPDATE ON messages
         BEGIN
             SELECT RAISE(ABORT, 'context is append only: no API may change a written row');
         END;

         CREATE TRIGGER IF NOT EXISTS context_cut_tail_only
         BEFORE DELETE ON messages
         WHEN OLD.seq < (SELECT MAX(seq) FROM messages WHERE session_id = OLD.session_id)
              AND EXISTS(SELECT 1 FROM sessions WHERE id = OLD.session_id)
         BEGIN
             SELECT RAISE(ABORT, 'context may only be cut at its tail');
         END;",
    )?;
    Ok(())
}

/// Turns a home's handover notes into the messages they are now, and drops the column.
///
/// # Invariant
///
/// Appended, never placed ahead of rows already sent; and in one transaction, because a
/// start that stopped between the insert and the drop would append the lesson twice.
/// See `docs/notes/server-handover.md`.
fn settle_handover(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    if !has_column(conn, "sessions", "handover") {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let notes: Vec<(i64, String)> = {
        let mut statement = tx.prepare(
            "SELECT id, handover FROM sessions
              WHERE handover IS NOT NULL AND TRIM(handover) <> ''",
        )?;
        let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (session_id, note) in notes {
        let value = json!({"role": "user", "text": note});
        tx.execute(
            "INSERT INTO messages (session_id, seq, kind, content, display, call_id, created_at)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE session_id = ?1),
                     'inject', ?2, ?3, NULL, ?4)",
            params![
                session_id,
                wire_item(Kind::Inject, &value).map(|item| item.to_string()),
                value.to_string(),
                now_millis()
            ],
        )?;
    }
    tx.execute("ALTER TABLE sessions DROP COLUMN handover", [])?;
    tx.commit()
}

/// The row that answers a call nothing answered, in the step the call is in.
fn interrupted_result(call_id: &str, call: &serde_json::Value) -> serde_json::Value {
    let mut payload = json!({
        "call_id": call_id,
        "output": interrupted_call(),
        "images": [],
        "step": call.get("step").cloned().unwrap_or_default(),
        "ok": false,
        "elapsed_ms": 0,
        "tool": call.get("name").and_then(|v| v.as_str()).unwrap_or_default(),
    });
    // The answer belongs to the step the call is in, not to one of its own.
    if let Some(turn) = call.get("turn") {
        payload["turn"] = turn.clone();
    }
    payload
}

/// Answers the calls a transcript ended inside, before a row stated its own step.
///
/// # Invariant
///
/// Runs once, on the open that adds `turn` and `step`, and *before* it: from then
/// on the question is a row's own columns, so an older call has to be answered while
/// the transcript still answers for it. A crash leaves the columns absent and the
/// next start asks again; answering twice does nothing, since the result it writes
/// is what the next question sees.
fn seal_calls(conn: &Connection) -> anyhow::Result<usize> {
    let rows: Vec<(i64, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT c.session_id, c.call_id, c.display FROM messages c
              WHERE c.kind = 'tool_call' AND c.call_id IS NOT NULL
                AND NOT EXISTS (
                    SELECT 1 FROM messages r
                     WHERE r.session_id = c.session_id AND r.kind = 'tool_result'
                       AND r.call_id = c.call_id)
              ORDER BY c.session_id, c.seq",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut answered = 0;
    for (session_id, call_id, display) in rows {
        let call: serde_json::Value = serde_json::from_str(&display).unwrap_or_default();
        let payload = interrupted_result(&call_id, &call);
        // Its own insert: `append_message` writes the columns this makes room for.
        conn.query_row(
            "INSERT INTO messages (session_id, seq, kind, content, display, call_id, created_at)
             VALUES (
                ?1,
                (SELECT COALESCE(MAX(seq), 0) + 1 FROM messages WHERE session_id = ?1),
                ?2, ?3, ?4, ?5, ?6
             )
             RETURNING seq",
            params![
                session_id,
                Kind::ToolResult.as_str(),
                wire_item(Kind::ToolResult, &payload).map(|item| item.to_string()),
                serde_json::to_string(&payload)?,
                call_id,
                now_millis()
            ],
            |r| r.get::<_, i64>(0),
        )?;
        conn.execute(
            "UPDATE tool_calls SET output = ?1, status = 'cancelled', finished_at = ?2
              WHERE session_id = ?3 AND call_id = ?4",
            params![interrupted_call(), now_millis(), session_id, call_id],
        )?;
        answered += 1;
    }
    Ok(answered)
}

/// Gives the rows written before turn and step were columns the ones their payload
/// already names.
///
/// # Invariant
///
/// Reads the payload, never guesses: a row that names neither stays NULL, which is
/// how "belongs to no step" is spelled. A payload that is not JSON is skipped
/// rather than failing the migration of a whole home.
fn backfill_steps(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE messages
            SET turn = json_extract(display, '$.turn'),
                step = json_extract(display, '$.step')
          WHERE json_valid(display)
            AND (json_extract(display, '$.turn') IS NOT NULL
                 OR json_extract(display, '$.step') IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// Gives the rows a version-1 home wrote the item their requests will send.
///
/// # Invariant
///
/// The split itself is the version step, which renames the column before the database
/// opens; this applies the writer's own rule to the rows that predate it, so what a row
/// sends has one spelling. A row with no `content` and a wire form of its own was never
/// split, which makes this a no-op on a home that has been through it.
fn backfill_wire_items(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    if !has_column(conn, "messages", "content") || !has_column(conn, "messages", "display") {
        return Ok(());
    }
    let rows: Vec<(i64, String)> = conn
        .prepare("SELECT id, kind FROM messages WHERE content IS NULL ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, kind) in rows {
        let display: String = conn.query_row(
            "SELECT display FROM messages WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let value = serde_json::from_str(&display).unwrap_or(serde_json::Value::Null);
        // No wire form is no split: a `system` or `tools` row keeps `content` empty.
        let Some(content) = Kind::parse(&kind).and_then(|kind| wire_item(kind, &value)) else {
            continue;
        };
        conn.execute(
            "UPDATE messages SET content = ?1, call_id = ?2 WHERE id = ?3",
            params![
                content.to_string(),
                value.get("call_id").and_then(|v| v.as_str()),
                id
            ],
        )?;
    }
    Ok(())
}

/// Gives every reasoning row already on disk the two arrays an input item has.
///
/// # Invariant
///
/// Additive and idempotent: a field the item already states as an array keeps its
/// bytes, no text moves between the two streams, and no row is dropped. A row that
/// omits one was written by a build that omitted it, and re-sending that row is what a
/// session cannot recover from on its own. See `docs/notes/server-store.md`.
fn repair_reasoning_items(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    if !has_column(conn, "messages", "content") {
        return Ok(());
    }
    let rows: Vec<(i64, String)> = conn
        .prepare(
            "SELECT id, content FROM messages
              WHERE kind = 'reasoning' AND content IS NOT NULL
                AND json_extract(content, '$.type') = 'reasoning'
                AND (COALESCE(json_type(content, '$.content'), '') <> 'array'
                     OR COALESCE(json_type(content, '$.summary'), '') <> 'array')",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    // The append-only guard refuses this UPDATE. Drop it for the rewrite;
    // the final batch restores it.
    conn.execute_batch("DROP TRIGGER IF EXISTS context_no_update")?;
    for (id, content) in rows {
        let Ok(mut item) = serde_json::from_str::<serde_json::Value>(&content) else {
            continue;
        };
        for key in ["content", "summary"] {
            if !item
                .get(key)
                .map(serde_json::Value::is_array)
                .unwrap_or(false)
            {
                item[key] = json!([]);
            }
        }
        conn.execute(
            "UPDATE messages SET content = ?1 WHERE id = ?2",
            params![item.to_string(), id],
        )?;
    }
    Ok(())
}

impl Store {
    /// Opens (and creates) the database at `path`, taking `:memory:` literally.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if path != Path::new(":memory:") {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
                // Beside the database, because that is the one place that knows
                // where it is. See `docs/notes/server-pictures.md`.
                crate::image::pictures::install(&parent.join("pictures"));
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let version = conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        if version > STORE_SCHEMA_VERSION {
            anyhow::bail!(
                "the store schema is version {version}, newer than this build's {STORE_SCHEMA_VERSION}"
            );
        }
        if version < STORE_SCHEMA_VERSION {
            // Retries can find the old guard; repairs rewrite rows and migrate restores it.
            conn.execute_batch("DROP TRIGGER IF EXISTS context_no_update;")?;
            conn.execute_batch(schema())?;
            migrate(&conn)?;
            conn.pragma_update(None, "user_version", STORE_SCHEMA_VERSION)?;
            tracing::info!(
                from = version,
                to = STORE_SCHEMA_VERSION,
                "store schema migrated"
            );
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    /// The connection every picture and upload row is read and written through.
    ///
    /// # Invariant
    ///
    /// One handle, because `image::uploads` writes the table `pictures` rows are keyed
    /// by and the two have to agree about a copy that was just made.
    pub fn picture_conn(&self) -> Arc<Mutex<Connection>> {
        self.conn.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A poisoned mutex is safe to recover: the WAL keeps the database consistent.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // -- sessions ----------------------------------------------------------

    /// Creates a session on a model, on a machine, in the worktree it was born in.
    ///
    /// # Invariant
    ///
    /// Both model columns are written, and `model_name` is the same model without
    /// its provider. A renamed column keeps its `NOT NULL`, so a row that named
    /// only one of them could not be inserted at all -- and a bare name is right
    /// for a row the roster cannot place.
    ///
    /// The worktree is written with the directory it was made at, in one statement.
    pub fn create_session_on(
        &self,
        name: &str,
        model: &str,
        cwd: &str,
        remote: Option<&str>,
        worktree: Option<&str>,
    ) -> anyhow::Result<i64> {
        if name.trim().is_empty() {
            anyhow::bail!("session name must not be empty");
        }
        let now = now_millis();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO sessions (name, status, model, model_name, cwd, created_at, updated_at,
                                   remote, worktree, worktree_merged, worktree_changed)
             VALUES (?1, 'idle', ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9)",
            params![
                name,
                model,
                bare_model(model),
                cwd,
                now,
                remote,
                worktree,
                // A worktree is made at the main line's own commit and touches nothing,
                // so this is read, not guessed.
                worktree.map(|_| 1i64),
                worktree.map(|_| 0i64)
            ],
        )
        .map_err(|e| duplicate_session(name, e))?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The columns a table declares, in declaration order.
    ///
    /// # Invariant
    ///
    /// Asked of the schema, never of a list in this file: a column a later version
    /// adds is exactly the column a hand-written copy forgets.
    fn columns_of(conn: &rusqlite::Connection, table: &str) -> anyhow::Result<Vec<String>> {
        let mut statement = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
        let rows = statement.query_map(params![table], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Copies a session's transcript into a new name, row for row.
    ///
    /// # Invariant
    ///
    /// The two sessions read the same: same rows at the same `seq`, same model,
    /// placement and last measurement. One transaction, so a copy taken while a turn
    /// writes holds every row or none. The target must be a free name and the source
    /// must exist. See `docs/notes/server-store.md`.
    ///
    /// It owns no worktree even when the source does: a branch has one session.
    /// A `dream` copy: see `Dream`.
    pub fn clone_session(
        &self,
        source: &str,
        name: &str,
        dream: Option<Dream>,
    ) -> anyhow::Result<CloneReport> {
        if name.trim().is_empty() {
            anyhow::bail!("session name must not be empty");
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let now = now_millis();
        // Every column is sent or named here; neither stops the copy.
        // See `docs/notes/server-store.md`.
        const PLACED: &[&str] = &[
            // Sent as they are.
            "model",
            "model_name",
            "cwd",
            "context_limit",
            "thinking_effort",
            "context_tokens",
            "tape_tokens",
            "context_generation",
            "cached_tokens",
            "tps",
            "ttft_ms",
            "remote",
            "monitor_seq",
            "cache_tier",
            "live_compact_mode",
            "prefix_cache_plan",
            // Sent, but decided here rather than copied.
            "name",
            "status",
            "created_at",
            "updated_at",
            "cache_keepalive",
            "mode",
            "live_compact",
            "dream_of",
            "dreamed_checkpoint_id",
            // Named, and deliberately not copied.
            "id",
            "target",
            "ended_at",
            "live_compact_origin_seq",
            "live_compact_baseline_tokens",
            "canceled",
            "waiting_until",
            "live_compact_interval_tokens",
            "live_compact_interval_effective",
            "worktree",
            "worktree_merged",
            "worktree_changed",
            "mentor_of",
            "answer_headers_ms",
            "keepalive_handoff_at",
        ];
        let unknown: Vec<String> = Self::columns_of(&tx, "sessions")?
            .into_iter()
            .filter(|column| !PLACED.contains(&column.as_str()))
            .collect();
        if !unknown.is_empty() {
            anyhow::bail!(
                "sessions declares {} that clone_session does not place; \
                 send it or name it as deliberately absent",
                unknown.join(", ")
            );
        }
        // `status` says what the session is doing now; the copy is doing nothing.
        let copied = tx
            .execute(
                "INSERT INTO sessions (name, status, model, model_name, cwd, created_at,
                                       updated_at, context_limit, thinking_effort,
                                       context_tokens, tape_tokens, context_generation, cached_tokens,
                                       tps, ttft_ms, remote, monitor_seq,
                                       cache_tier, cache_keepalive, mode, live_compact,
                                       live_compact_mode,
                                       prefix_cache_plan,
                                       dream_of, dreamed_checkpoint_id)
                 SELECT ?2, 'idle', model, model_name, cwd, ?3, ?3, context_limit,
                        thinking_effort, context_tokens, tape_tokens, context_generation, cached_tokens,
                        tps, ttft_ms, remote, monitor_seq, cache_tier,
                        CASE WHEN ?4 IS NULL THEN cache_keepalive ELSE 0 END,
                        CASE WHEN ?4 IS NULL THEN mode ELSE 'work' END,
                        CASE WHEN ?4 IS NULL THEN NULL ELSE 0 END,
                        live_compact_mode,
                        prefix_cache_plan,
                        ?4, ?5
                   FROM sessions WHERE name = ?1",
                params![
                    source,
                    name,
                    now,
                    dream.map(|d| d.source),
                    dream.map(|d| d.generation)
                ],
            )
            .map_err(|e| duplicate_session(name, e))?;
        // No row means the source is not there; the transaction drops unwritten.
        if copied == 0 {
            anyhow::bail!("no session named {source:?} to clone");
        }
        let id = tx.last_insert_rowid();
        // A message row travels whole; only its id and owner are new.
        let owned = ["id", "session_id"];
        let columns: Vec<String> = Self::columns_of(&tx, "messages")?
            .into_iter()
            .filter(|column| !owned.contains(&column.as_str()))
            .map(|column| format!("\"{column}\""))
            .collect();
        let list = columns.join(", ");
        let rows = tx.execute(
            &format!(
                "INSERT INTO messages (session_id, {list})
                 SELECT ?2, {list}
                   FROM messages WHERE session_id = (SELECT id FROM sessions WHERE name = ?1)
                   ORDER BY seq"
            ),
            params![source, id],
        )?;
        let last_seq = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM messages WHERE session_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(CloneReport { id, rows, last_seq })
    }

    /// The latest checkpoint of a session: the generation a dream is named for.
    /// `None` is generation 0.
    pub fn latest_checkpoint_id(&self, session_id: i64) -> anyhow::Result<Option<i64>> {
        let conn = self.lock();
        let id = conn
            .query_row(
                "SELECT id FROM live_compact_checkpoints
                  WHERE session_id = ?1 ORDER BY id DESC LIMIT 1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id)
    }

    /// Every live dream of a source, oldest first: at most one is allowed.
    pub fn dreams_of(&self, source: i64) -> anyhow::Result<Vec<(i64, String)>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT id, name FROM sessions WHERE dream_of = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![source], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Marks the generation a source last dreamed, so the next fire of the same
    /// generation sends the time notice instead.
    pub fn set_dreamed_checkpoint(&self, id: i64, generation: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET dreamed_checkpoint_id = ?2 WHERE id = ?1",
            params![id, generation],
        )?;
        Ok(())
    }

    /// Lets a generation dream again, but only while the source still marks that
    /// generation.
    pub fn reset_dreamed_checkpoint(&self, id: i64, generation: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET dreamed_checkpoint_id = NULL
              WHERE id = ?1 AND dreamed_checkpoint_id = ?2",
            params![id, generation],
        )?;
        Ok(())
    }

    /// When a heartbeat asked this session to hand off, if one did.
    pub fn keepalive_handoff_at(&self, id: i64) -> anyhow::Result<Option<i64>> {
        let at = self
            .lock()
            .query_row(
                "SELECT keepalive_handoff_at FROM sessions WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(at)
    }

    /// Mutes the heartbeat until a client sends this session a new user prompt.
    ///
    /// # Invariant
    ///
    /// Written before the handoff notice is delivered, so the turn it starts
    /// cannot re-arm the chain it just ended. See `docs/notes/server-dream.md`.
    pub fn mark_keepalive_handoff(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET keepalive_handoff_at = ?2 WHERE id = ?1",
            params![id, now_millis()],
        )?;
        Ok(())
    }

    /// Clears the mute for a genuine user prompt. A tool's handoff note does not.
    pub fn clear_keepalive_handoff(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET keepalive_handoff_at = NULL WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Dreams whose true-end discard was lost to a process exit: no owed row, no stop flag.
    pub fn orphan_dreams(&self) -> anyhow::Result<Vec<(i64, String, i64, Option<i64>)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.dream_of, s.dreamed_checkpoint_id FROM sessions s
              WHERE s.dream_of IS NOT NULL
                AND s.canceled = 0 AND s.waiting_until IS NULL
                AND NOT EXISTS (SELECT 1 FROM pending_tasks p
                                 WHERE p.session = s.name AND p.kind IN ('turn', 'inject'))",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Keeps a row's directory equal to where an endpoint put the session's shell.
    ///
    /// # Invariant
    ///
    /// Only an endpoint session writes this: a local row is the directory the
    /// session was made in. See `docs/notes/server-remote.md`.
    /// Records where a session's shells now run, after a move.
    ///
    /// # Invariant
    ///
    /// Both halves in one statement: a row naming the new machine with the old
    /// machine's directory would hand the next start a path that cannot exist there.
    pub fn set_session_placement(
        &self,
        name: &str,
        cwd: &str,
        remote: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE sessions SET cwd = ?1, remote = ?2 WHERE name = ?3",
            params![cwd, remote, name],
        )?;
        Ok(())
    }

    pub fn set_session_cwd(&self, name: &str, cwd: &str) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE sessions SET cwd = ?1 WHERE name = ?2 AND cwd IS NOT ?1",
            params![cwd, name],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, name: &str) -> anyhow::Result<bool> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let Some(id) = tx
            .query_row(
                "SELECT id FROM sessions WHERE name = ?1",
                params![name],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        // These tables have no session foreign key; none may leak into a reused name.
        tx.execute("DELETE FROM events WHERE session_id = ?1", params![id])?;
        // A draft left behind is settled at the next start into a row of a dead session.
        tx.execute("DELETE FROM drafts WHERE session_id = ?1", params![id])?;
        // The work it was owed, the jobs it started, and the answers it never read.
        for table in ["pending_tasks", "detached_jobs", "schedules"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE session = ?1"),
                params![name],
            )?;
        }
        // SPEC's Goal: the standing instruction the session was answering.
        tx.execute("DELETE FROM goals WHERE session_id = ?1", params![id])?;
        let n = tx.execute("DELETE FROM sessions WHERE name = ?1", params![name])?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// The provider payloads that only this session's rows refer to, so deleting
    /// the session can delete their files too.
    ///
    /// # Invariant
    ///
    /// Reachability is decided here, in SQL, over every row: a file another session
    /// still names -- a `handoff` copy, a second session that asked for the same item --
    /// has to stay. Ask before the rows go, because after them there is nothing left
    /// to ask about.
    pub fn orphaned_blobs(&self, name: &str) -> anyhow::Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT json_extract(display, '$.item.result_blob') FROM messages
              WHERE session_id = (SELECT id FROM sessions WHERE name = ?1)
                AND kind = 'builtin_call'
                AND json_extract(display, '$.item.result_blob') IS NOT NULL
                AND json_extract(display, '$.item.result_blob') NOT IN (
                    SELECT json_extract(display, '$.item.result_blob') FROM messages
                     WHERE session_id != (SELECT id FROM sessions WHERE name = ?1)
                       AND json_extract(display, '$.item.result_blob') IS NOT NULL)",
        )?;
        let ids = stmt
            .query_map(params![name], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Every session, the one whose turn ended last first.
    ///
    /// # Invariant
    ///
    /// The key is `ended_at`, or `created_at` for a session whose turn never
    /// ended, newest first. `name` breaks the tie and is unique, so the order is
    /// total, and the client sorts by the same two numbers. `updated_at` is not
    /// part of it: `set_session_tuning` rewrites that column, so ordering by it
    /// moved a row whenever a model was chosen. See `docs/notes/server-store.md`.
    pub fn list_sessions(&self) -> anyhow::Result<Vec<SessionRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "{} ORDER BY COALESCE(s.ended_at, s.created_at) DESC, s.name DESC",
            Self::SESSION_SELECT
        ))?;
        let rows = stmt
            .query_map([], Self::session_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The columns every session lookup returns, so the list and the single lookup
    /// cannot drift apart.
    ///
    /// # Invariant
    ///
    /// `model` is the whole model, and a row written before it said that keeps the
    /// bare name in `model_name`: this select reads both, so nothing that was pinned
    /// stops being pinned. A column is appended, never inserted: `session_row` reads
    /// these by position.
    const SESSION_SELECT: &'static str = "SELECT s.id, s.name, s.status,
                    COALESCE(s.model, s.model_name), s.cwd,
                    s.created_at, s.updated_at,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id) AS messages,
                    s.context_limit, s.thinking_effort,
                    s.context_tokens, s.cached_tokens, s.tps, s.ttft_ms, s.remote,
                    s.cache_tier, s.cache_keepalive, s.ended_at, s.mode,
                    s.live_compact, s.live_compact_interval_tokens, s.worktree,
                    s.worktree_merged, s.worktree_changed,
                    s.dream_of, s.dreamed_checkpoint_id, s.mentor_of,
                    s.live_compact_mode,
                    s.prefix_cache_plan, s.tape_tokens,
                    (SELECT g.state FROM goals g WHERE g.session_id = s.id) AS goal
             FROM sessions s";

    /// Every session in `error` because of a provider, with what a monitor turn
    /// still owes it.
    ///
    /// # Invariant
    ///
    /// The status is the trigger and the column is the memory, so a failure is
    /// reported once and once only, across restarts. See
    /// `docs/notes/server-monitor.md`.
    ///
    /// The origin is the gate, read from the failed turn's end row: a session that
    /// broke elsewhere stays in `error` and is nobody's report. A row predating
    /// the origin counts as "not the provider's".
    pub fn failures(&self) -> anyhow::Result<Vec<Failure>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, COALESCE(s.model, s.model_name),
                    s.monitor_seq,
                    COALESCE((SELECT MAX(m.seq) FROM messages m WHERE m.session_id = s.id), 0)
             FROM sessions s WHERE s.status = 'error'
               AND COALESCE((SELECT json_extract(e.payload, '$.origin') FROM events e
                             WHERE e.session_id = s.id AND e.kind = 'turn_end'
                             ORDER BY e.id DESC LIMIT 1), '') = 'provider'
             ORDER BY s.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Failure {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    model: r.get(2)?,
                    monitor_seq: r.get(3)?,
                    last_seq: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Records that a monitor turn has had this session's transcript, up to `seq`.
    ///
    /// # Invariant
    ///
    /// Written after the turn is handed over, never before: a crash between the
    /// two repeats a report, which is recoverable, where the other order loses one.
    pub fn mark_monitored(&self, session_id: i64, seq: i64) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE sessions SET monitor_seq = ?2 WHERE id = ?1",
            params![session_id, seq],
        )?;
        Ok(())
    }

    /// One monitor kind's own memory, or `0` when it has none.
    ///
    /// # Invariant
    ///
    /// Written after the thing it records is accepted, never before: a restart
    /// between the two repeats a handover, which is recoverable, where the other
    /// order loses one. See `docs/notes/server-monitor.md`.
    pub fn monitor_value(&self, kind: &str) -> anyhow::Result<i64> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT value FROM monitor_state WHERE kind = ?1",
                params![kind],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    pub fn set_monitor_value(&self, kind: &str, value: i64) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO monitor_state (kind, value) VALUES (?1, ?2)
             ON CONFLICT(kind) DO UPDATE SET value = ?2",
            params![kind, value],
        )?;
        Ok(())
    }

    /// The newest row of `session_id`, as the database has it.
    pub fn last_message_seq(&self, session_id: i64) -> anyhow::Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COALESCE((SELECT MAX(seq) FROM messages WHERE session_id = ?1), 0)",
            params![session_id],
            |r| r.get(0),
        )?)
    }

    /// A session's name, by row id: what a log row carries, so a reader need not join.
    pub fn name_of_session(&self, id: i64) -> anyhow::Result<Option<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT name FROM sessions WHERE id = ?1")?;
        Ok(stmt.query_row([id], |r| r.get(0)).optional()?)
    }

    pub fn get_session(&self, name: &str) -> anyhow::Result<Option<SessionRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!("{} WHERE s.name = ?1", Self::SESSION_SELECT))?;
        let row = stmt.query_row([name], Self::session_row).optional()?;
        Ok(row)
    }

    fn session_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
        Ok(SessionRow {
            id: r.get(0)?,
            name: r.get(1)?,
            status: parse_status(&r.get::<_, String>(2)?),
            model: r.get(3)?,
            cwd: r.get(4)?,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
            messages: r.get::<_, i64>(7)? as u64,
            context_limit: r.get::<_, Option<i64>>(8)?.map(|v| v as u8),
            thinking_effort: r.get(9)?,
            usage: protocol::Usage {
                context_tokens: r.get::<_, i64>(10)?.max(0) as u64,
                tape_tokens: r.get::<_, Option<i64>>(29)?.map(|n| n.max(0) as u64),
                cached_tokens: r.get::<_, Option<i64>>(11)?.map(|n| n.max(0) as u64),
                tps: r.get(12)?,
                ttft_ms: r.get::<_, Option<i64>>(13)?.map(|ms| ms.max(0) as u64),
            },
            remote: r.get(14)?,
            cache_tier: r.get(15)?,
            cache_keepalive: r.get::<_, i64>(16)? != 0,
            ended_at: r.get(17)?,
            mode: crate::explore::Mode::of(r.get::<_, Option<String>>(18)?.as_deref()),
            live_compact_enabled: r.get::<_, Option<i64>>(19)?.map(|stated| stated != 0),
            live_compact_interval_tokens: r
                .get::<_, Option<i64>>(20)?
                .map(|tokens| tokens.max(0) as u64),
            worktree: r.get(21)?,
            worktree_merged: r.get::<_, Option<i64>>(22)?.map(|v| v != 0),
            worktree_changed: r.get::<_, Option<i64>>(23)?.map(|v| v != 0),
            dream_of: r.get(24)?,
            dreamed_checkpoint_id: r.get(25)?,
            mentor_of: r.get(26)?,
            live_compact_mode: r
                .get::<_, Option<String>>(27)?
                .and_then(|mode| crate::live_compact::CompactMode::parse(&mode)),
            prefix_cache_plan: r.get::<_, Option<i64>>(28)?.map(|stated| stated != 0),
            goal: r
                .get::<_, Option<String>>(30)?
                .map(|word| crate::goal::State::of(Some(&word))),
        })
    }

    /// Records what a session was told to use: the model and the tuning beside it.
    ///
    /// # Invariant
    ///
    /// All of it in one statement, so no reader sees half-applied tuning. `model`
    /// is `provider/model_name`, and `None` puts the session back on the server's
    /// own model, whose name only the caller knows.
    pub fn set_session_tuning(
        &self,
        id: i64,
        model: Option<&str>,
        context_limit: Option<u8>,
        thinking_effort: Option<&str>,
        default_model: &str,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions
                SET model = COALESCE(?1, ?2),
                    context_limit = ?3,
                    thinking_effort = ?4,
                    -- Another endpoint has its own latency: what the old one needed
                    -- says nothing about it, so the record travels with the model
                    -- and not with the name.
                    answer_headers_ms = CASE
                        WHEN model IS COALESCE(?1, ?2) THEN answer_headers_ms
                        ELSE NULL
                    END,
                    updated_at = ?5
              WHERE id = ?6",
            params![
                model,
                default_model,
                context_limit.map(|v| v as i64),
                thinking_effort,
                now_millis(),
                id
            ],
        )?;
        Ok(())
    }

    /// The session's static tier and heartbeat switch, written apart from tuning.
    pub fn set_session_cache(
        &self,
        id: i64,
        tier: Option<&str>,
        keepalive: bool,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions
                SET cache_tier = ?1,
                    cache_keepalive = ?2,
                    updated_at = ?3
              WHERE id = ?4",
            params![tier, i64::from(keepalive), now_millis(), id],
        )?;
        Ok(())
    }

    /// Whether this session's head carries the one-shot meta plan.
    ///
    /// # Invariant
    ///
    /// Read when the head is stamped, never re-rendered: changing it moves only
    /// sessions that have no head yet, and a session already under way keeps the
    /// head it was sent.
    pub fn set_session_prefix_cache_plan(&self, id: i64, plan: Option<bool>) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET prefix_cache_plan = ?1, updated_at = ?2 WHERE id = ?3",
            params![plan.map(i64::from), now_millis(), id],
        )?;
        Ok(())
    }

    /// A session's own live compact: the switch, the threshold, and the request
    /// they stop owing.
    ///
    /// # Invariant
    ///
    /// Switching off drops a request already queued. The notice is the server
    /// asking, so a session that is no longer asked owes no summary, and a
    /// checkpoint written for a request nobody wants would fold a segment the
    /// operator just said to keep.
    pub fn set_session_live_compact(
        &self,
        id: i64,
        session: &str,
        enabled: Option<bool>,
        interval_tokens: Option<u64>,
        mode: Option<crate::live_compact::CompactMode>,
    ) -> anyhow::Result<()> {
        let interval_tokens = interval_tokens.map(i64::try_from).transpose()?;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET live_compact = ?1, live_compact_interval_tokens = ?2,
                    live_compact_mode = ?3,
                    updated_at = ?4
              WHERE id = ?5",
            params![
                enabled.map(i64::from),
                interval_tokens,
                mode.map(|mode| mode.as_str()),
                now_millis(),
                id
            ],
        )?;
        // Off, a new base or a new projection: the old ask measured another contract.
        if enabled == Some(false) || interval_tokens.is_some() || mode.is_some() {
            tx.execute(
                "UPDATE sessions SET live_compact_interval_effective = NULL WHERE id = ?1",
                params![id],
            )?;
        }
        if enabled == Some(false) || mode.is_some() {
            tx.execute(
                "DELETE FROM pending_tasks
                  WHERE session = ?1 AND kind = 'inject'
                    AND json_extract(payload, '$.live_compact') IS NOT NULL",
                params![session],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What a session's worktree holds, as its repository answered.
    pub fn set_worktree_state(&self, id: i64, merged: bool, changed: bool) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET worktree_merged = ?1, worktree_changed = ?2 WHERE id = ?3",
            params![i64::from(merged), i64::from(changed), id],
        )?;
        Ok(())
    }

    /// What this session is for, in `explore`'s spelling, as a named command set it.
    pub fn set_session_mode(&self, id: i64, mode: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET mode = ?1, updated_at = ?2 WHERE id = ?3",
            params![mode, now_millis(), id],
        )?;
        Ok(())
    }

    pub fn set_status(&self, id: i64, status: SessionStatus) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET status = ?1 WHERE id = ?2",
            params![status_name(status), id],
        )?;
        Ok(())
    }

    /// Records what one stop leaves a session: canceled, or a wait with its clock.
    ///
    /// # Invariant
    ///
    /// The two are exclusive. SPEC's `cancel` continues a session that was running
    /// and not waiting at the next start, and a session inside `wait` by its own
    /// clock instead; neither flag is a session that was idle. One write, so a row
    /// can never say both, and a start that picks either up clears both.
    pub fn record_stop(
        &self,
        id: i64,
        canceled: bool,
        waiting_until: Option<i64>,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET canceled = ?1, waiting_until = ?2 WHERE id = ?3",
            params![i64::from(canceled), waiting_until, id],
        )?;
        Ok(())
    }

    /// Every session a stop left owing a turn, oldest first.
    ///
    /// # Invariant
    ///
    /// Read once, by the start that inherits them: a canceled session continues
    /// even when no pending row survived, which is what makes the flag the memory
    /// rather than a decoration on the rows.
    pub fn canceled_sessions(&self) -> anyhow::Result<Vec<(i64, String)>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT id, name FROM sessions WHERE canceled <> 0 ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every session a stop left inside `wait`, with the instant that wait ends.
    ///
    /// # Invariant
    ///
    /// Read once, by the start that inherits them, and consumed there: a wait is a
    /// fact about one turn, so a row that keeps it would resume a turn that ended.
    pub fn waiting_sessions(&self) -> anyhow::Result<Vec<(i64, String, i64)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, waiting_until FROM sessions \
             WHERE waiting_until IS NOT NULL ORDER BY waiting_until, id",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -- transcript --------------------------------------------------------

    /// Appends a message and returns its sequence number within the session.
    pub fn append_message(
        &self,
        session_id: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<i64> {
        Self::append_message_conn(&self.lock(), session_id, kind, content)
    }

    pub(crate) fn append_message_conn(
        conn: &rusqlite::Connection,
        session_id: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<i64> {
        check_tool_result(conn, session_id, kind, content)?;
        let seq: i64 = conn.query_row(
            "INSERT INTO messages
                 (session_id, seq, kind, content, display, call_id, turn, step, created_at)
             VALUES (
                ?1,
                -- Slots 1 through 5 are reserved for the head; the first transcript row is 6.
                -- A draft that reserved a number keeps it, so this row goes after every
                -- reservation: no append may take a row a stream is already drawn as.
                (SELECT MAX(COALESCE((SELECT MAX(seq) FROM messages WHERE session_id = ?1), 5),
                            COALESCE((SELECT MAX(seq) FROM drafts  WHERE session_id = ?1), 5)) + 1),
                ?2,
                ?3,
                ?4,
                ?5,
                ?6,
                ?7,
                ?8
             )
             RETURNING seq",
            params![
                session_id,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(content)?,
                content.get("call_id").and_then(|v| v.as_str()),
                content
                    .get("turn")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as i64),
                content
                    .get("step")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as i64),
                now_millis()
            ],
            |r| r.get(0),
        )?;
        Ok(seq)
    }

    /// Writes a row at the number its item's stream reserved.
    ///
    /// # Invariant
    ///
    /// Only a caller that kept a reservation uses this: the number is the one the
    /// deltas carried, so the row that settles an item is the row a front-end has been
    /// drawing, not a second copy beside it. A number already written is an error,
    /// never a second row on it.
    pub fn append_message_at(
        &self,
        session_id: i64,
        seq: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<()> {
        let conn = self.lock();
        check_tool_result(&conn, session_id, kind, content)?;
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE session_id = ?1 AND seq = ?2)",
            params![session_id, seq],
            |row| row.get(0),
        )?;
        if taken {
            anyhow::bail!("row {seq} of this session is already written");
        }
        conn.execute(
            "INSERT INTO messages
                 (session_id, seq, kind, content, display, call_id, turn, step, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session_id,
                seq,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(content)?,
                content.get("call_id").and_then(|v| v.as_str()),
                content
                    .get("turn")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as i64),
                content
                    .get("step")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as i64),
                now_millis()
            ],
        )?;
        Ok(())
    }

    /// Drops every row after `seq`, returning how many went.
    ///
    /// # Invariant
    ///
    /// Only a failed request attempt's own rows: its window was pinned to `seq`
    /// before the request was sent, so a row beyond it is one that attempt wrote,
    /// and the retry that follows has to send what the first attempt sent. See
    /// `docs/notes/server-store.md`.
    /// The input tokens the last measurement counted for this session; 0 when none yet.
    pub fn measured_input_tokens(&self, session_id: i64) -> anyhow::Result<u64> {
        let tokens: i64 = self.lock().query_row(
            "SELECT context_tokens FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        Ok(tokens.max(0) as u64)
    }

    /// Complete tape positions in the last measurement, falling back for ordinary providers.
    pub fn measured_tape_tokens(&self, session_id: i64) -> anyhow::Result<u64> {
        let tokens: i64 = self.lock().query_row(
            "SELECT COALESCE(tape_tokens, context_tokens) FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        Ok(tokens.max(0) as u64)
    }

    pub fn truncate_after(&self, session_id: i64, seq: i64) -> anyhow::Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let discarded = {
            let mut statement = tx.prepare(
                "SELECT id FROM live_compact_checkpoints
                 WHERE session_id = ?1 AND result_seq > ?2",
            )?;
            let rows = statement.query_map(params![session_id, seq], |row| row.get::<_, i64>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for checkpoint in &discarded {
            tx.execute(
                "DELETE FROM live_compact_artifacts WHERE checkpoint_id = ?1",
                params![checkpoint],
            )?;
            tx.execute(
                "DELETE FROM live_compact_checkpoints WHERE id = ?1",
                params![checkpoint],
            )?;
        }
        // One row at a time from the tail: the append-only trigger aborts a bulk delete.
        let mut count = 0usize;
        loop {
            let removed = tx.execute(
                "DELETE FROM messages
                  WHERE session_id = ?1
                    AND seq = (SELECT MAX(seq) FROM messages WHERE session_id = ?1)
                    AND seq > ?2",
                params![session_id, seq],
            )?;
            if removed == 0 {
                break;
            }
            count += removed;
        }
        if !discarded.is_empty() {
            let context_tokens = tx.query_row(
                "SELECT context_tokens FROM sessions WHERE id = ?1",
                params![session_id],
                |row| row.get::<_, i64>(0),
            )?;
            let checkpoints = i64::try_from(discarded.len())?;
            let trigger_advance = if context_tokens == 0 { 0 } else { 1 };
            // Cancel the trigger's conditional +1, leaving one generation rewind per checkpoint.
            tx.execute(
                // The four measured columns go together: the transcript they billed is
                // gone, so the rate describes nothing here.
                "UPDATE sessions SET live_compact_baseline_tokens = NULL,
                        live_compact_interval_effective = NULL,
                        context_tokens = 0, tape_tokens = NULL, cached_tokens = NULL,
                        tps = NULL, ttft_ms = NULL,
                        context_generation = context_generation - ?2
                 WHERE id = ?1",
                params![session_id, checkpoints + trigger_advance],
            )?;
        }
        tx.commit()?;
        Ok(count)
    }

    /// Every column of one session's row, as JSON, by column name.
    ///
    /// # Invariant
    ///
    /// `stmt.column_names()` is the source, never a list written here: the table is
    /// what says what a session holds, so a column a migration adds is published to
    /// every client without another edit. A column this build does not know is data,
    /// not an error.
    pub fn session_state(
        &self,
        name: &str,
    ) -> anyhow::Result<std::collections::BTreeMap<String, serde_json::Value>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM sessions WHERE name = ?1")?;
        let columns: Vec<String> = stmt
            .column_names()
            .iter()
            .map(|column| (*column).to_string())
            .collect();
        let row = stmt.query_row(params![name], |row| {
            let mut held = std::collections::BTreeMap::new();
            for (at, column) in columns.iter().enumerate() {
                let value = match row.get_ref(at)? {
                    rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => serde_json::json!(n),
                    rusqlite::types::ValueRef::Real(f) => serde_json::json!(f),
                    rusqlite::types::ValueRef::Text(t) => {
                        serde_json::Value::String(String::from_utf8_lossy(t).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(b) => serde_json::json!(b.len()),
                };
                held.insert(column.clone(), value);
            }
            Ok(held)
        });
        match row {
            Ok(held) => Ok(held),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(Default::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Where the transcript now ends, `0` for an empty one.
    pub fn last_seq(&self, session_id: i64) -> anyhow::Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?)
    }

    /// Rows in an inclusive `seq` window, oldest first. See `docs/notes/server-store.md`.
    pub fn messages_between(
        &self,
        session_id: i64,
        first: i64,
        last: i64,
    ) -> anyhow::Result<Transcript> {
        let conn = self.lock();
        // One statement: rows and status from the same snapshot. Both
        // sub-selects coalesce so a missing id reads empty and idle.
        let (last_seq, status): (i64, SessionStatus) = conn.query_row(
            "SELECT COALESCE((SELECT MAX(seq) FROM messages WHERE session_id = ?1), 0),
                    COALESCE((SELECT status FROM sessions WHERE id = ?1), 'idle')",
            params![session_id],
            |r| Ok((r.get(0)?, parse_status(&r.get::<_, String>(1)?))),
        )?;
        let mut stmt = conn.prepare(
            "SELECT seq, kind, display FROM messages
             WHERE session_id = ?1 AND seq >= ?2 AND seq <= ?3
             ORDER BY seq ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let messages = rows
            .into_iter()
            .map(|(seq, kind, content)| MessageRow::parse(seq, &kind, &content))
            .collect();
        Ok(Transcript {
            last_seq,
            status,
            messages,
        })
    }

    /// The session's last answer: the last assistant `text` row.
    ///
    /// # Invariant
    ///
    /// A `text` row is either a user message or the assistant's own words; the
    /// last assistant one is the answer of the turn that just ended, so a
    /// reader that wants the answer does not have to read the whole transcript
    /// to find it.
    pub fn last_answer(&self, session_id: i64) -> anyhow::Result<Option<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT display FROM messages WHERE session_id = ?1 AND kind = 'text' \
             ORDER BY seq DESC LIMIT 8",
        )?;
        let rows = stmt.query_map(params![session_id], |r| r.get::<_, String>(0))?;
        for row in rows {
            let display = row?;
            let value: serde_json::Value =
                serde_json::from_str(&display).unwrap_or(serde_json::Value::Null);
            if value.get("role").and_then(|v| v.as_str()) == Some("assistant")
                && let Some(text) = value.get("text").and_then(|v| v.as_str())
            {
                return Ok(Some(text.to_string()));
            }
        }
        Ok(None)
    }

    /// The provider's last input measurement and the transcript generation it belongs to.
    pub fn context_measurement(&self, session_id: i64) -> anyhow::Result<(u64, u64)> {
        let conn = self.lock();
        let (tokens, generation): (i64, i64) = conn.query_row(
            "SELECT context_tokens, context_generation FROM sessions WHERE id = ?1",
            params![session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((tokens.max(0) as u64, generation.max(0) as u64))
    }

    /// Input tokens the provider reported for the last request, or 0 if this
    /// session has not made one yet.
    pub fn context_tokens(&self, session_id: i64) -> anyhow::Result<u64> {
        Ok(self.context_measurement(session_id)?.0)
    }

    /// The transcript generation a context notice belongs to.
    pub fn context_generation(&self, session_id: i64) -> anyhow::Result<u64> {
        Ok(self.context_measurement(session_id)?.1)
    }

    /// What one request measured: input tokens, what of them was cached, the
    /// throughput and the first-token delay.
    ///
    /// # Invariant
    ///
    /// One statement: the four are one measurement, and a window that read the
    /// context of one request beside the rate of another would be a lie the row
    /// cannot explain.
    pub fn set_usage_for_generation(
        &self,
        session_id: i64,
        generation: u64,
        usage: protocol::Usage,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET context_tokens = ?1, tape_tokens = ?2, cached_tokens = ?3, tps = ?4, \
             ttft_ms = ?5 WHERE id = ?6 AND context_generation = ?7",
            params![
                usage.context_tokens as i64,
                usage.tape_tokens.map(|n| n as i64),
                usage.cached_tokens.map(|n| n as i64),
                usage.tps,
                usage.ttft_ms.map(|ms| ms as i64),
                session_id,
                generation as i64
            ],
        )?;
        Ok(())
    }

    /// The prompt in slot 1, the fixed first row of the context.
    ///
    /// # Invariant
    ///
    /// Read by position, never by kind: slot 1 is the head. Version 5 sessions
    /// were moved there by the 5-to-6 migrator before this build opened them, so
    /// no walk is needed and storage order is send order. A slot holding more than
    /// one row is read as its newest: that is the row the last request sent.
    pub fn prompt(&self, session_id: i64) -> anyhow::Result<Option<Prompt>> {
        let conn = self.lock();
        // Version 7 keeps the head in five rows: 1, 3, 4, 5.
        let cell = |seq: i64, kinds: &[&str]| -> anyhow::Result<Option<serde_json::Value>> {
            let placeholders = std::iter::repeat_n("?", kinds.len())
                .collect::<Vec<_>>()
                .join(", ");
            let mut statement = conn.prepare(&format!(
                "SELECT display FROM messages\n                 WHERE session_id = ?1 AND seq = ?2 AND kind IN ({placeholders})\n                 ORDER BY id DESC LIMIT 1"
            ))?;
            let mut bound: Vec<&dyn rusqlite::ToSql> = vec![&session_id, &seq];
            for kind in kinds {
                bound.push(kind);
            }
            let display = statement
                .query_row(rusqlite::params_from_iter(bound), |r| r.get::<_, String>(0))
                .optional()?;
            Ok(display.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok()))
        };
        let instructions = cell(1, &["instructions", "system"])?;
        let Some(instructions) = instructions else {
            return Ok(None);
        };
        let get = |row: &serde_json::Value, key: &str| -> serde_json::Value {
            row.get(key).cloned().unwrap_or(serde_json::Value::Null)
        };
        let agents = cell(3, &["agents_md"])?;
        let plan = cell(4, &["index"])?;
        let info = cell(5, &["info"])?;
        // The one-row `system` spelling already holds the whole prompt.
        if get(&instructions, "instructions").is_string()
            && agents.is_none()
            && plan.is_none()
            && info.is_none()
            && instructions.get("tail").is_some()
        {
            return Ok(serde_json::from_value(instructions).ok());
        }
        let mut merged = serde_json::Map::new();
        for (key, value) in instructions.as_object().unwrap_or(&serde_json::Map::new()) {
            merged.insert(key.clone(), value.clone());
        }
        for row in [agents, plan, info].into_iter().flatten() {
            for (key, value) in row.as_object().unwrap_or(&serde_json::Map::new()) {
                merged.insert(key.clone(), value.clone());
            }
        }
        // An unreadable head is an error, never a missing one: the caller writes
        // the head when this answers None.
        let merged = serde_json::Value::Object(merged);
        serde_json::from_value(merged.clone()).with_context(|| {
            format!(
                "session {session_id} has a prompt row this build cannot read (fields: {})",
                merged
                    .as_object()
                    .map(|fields| fields.keys().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_default()
            )
        })
    }

    /// Appends a row at an explicit slot. The head uses slots 1 and 2, written
    /// after the user's line at 3.
    fn append_head_conn(
        conn: &rusqlite::Connection,
        session_id: i64,
        seq: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<()> {
        conn.execute(
            "INSERT INTO messages
                 (session_id, seq, kind, content, display, call_id, turn, step, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, ?6)",
            params![
                session_id,
                seq,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(content)?,
                now_millis()
            ],
        )?;
        Ok(())
    }

    /// Stores the prompt as four head rows: 1, 3, 4 and 5.
    pub fn append_prompt(&self, session_id: i64, prompt: &Prompt) -> anyhow::Result<i64> {
        let conn = self.lock();
        // Written once: a second write is refused, so a misread head cannot be
        // appended again.
        for (seq, kind) in [
            (1, "instructions"),
            (3, "agents_md"),
            (4, "index"),
            (5, "info"),
        ] {
            let taken: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages\n                  WHERE session_id = ?1 AND seq = ?2 AND kind = ?3)",
                params![session_id, seq, kind],
                |r| r.get(0),
            )?;
            if taken {
                anyhow::bail!(
                    "session {session_id} already has a head row at {seq} ({kind}); context is \
                     append and cut only"
                );
            }
        }
        let instructions = serde_json::json!({ "instructions": prompt.instructions });
        Self::append_head_conn(&conn, session_id, 1, Kind::Instructions, &instructions)?;
        let agents = serde_json::json!({ "agents_md": prompt.agents_md });
        Self::append_head_conn(&conn, session_id, 3, Kind::AgentsMd, &agents)?;
        let plan = serde_json::json!({
            "plan": prompt.plan,
            "rooted": prompt.rooted,
            "plan_explicit": prompt.plan_explicit,
            "plan_cached": prompt.plan_cached,
        });
        Self::append_head_conn(&conn, session_id, 4, Kind::PlanRow, &plan)?;
        let info = serde_json::json!({
            "tail": prompt.tail,
            "parameters": prompt.parameters,
            "cwd": prompt.cwd,
            "model": prompt.model,
            "remote": prompt.remote,
        });
        Self::append_head_conn(&conn, session_id, 5, Kind::Info, &info)?;
        Ok(1)
    }

    /// The tool set in slot 2, the fixed second row of the context.
    ///
    /// # Invariant
    ///
    /// Read by position, never by kind: slot 2 is the head. Version 5 sessions
    /// were moved there by the 5-to-6 migrator before this build opened them.
    pub fn tool_set(&self, session_id: i64) -> anyhow::Result<Option<ToolSet>> {
        let conn = self.lock();
        let display = conn
            .query_row(
                "SELECT display FROM messages WHERE session_id = ?1 AND seq = 2 AND kind = 'tools'",
                params![session_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(display.and_then(|d| serde_json::from_str::<ToolSet>(&d).ok()))
    }

    /// Writes the head once. Context has two operations, append and cut, and a schema
    /// is neither.
    ///
    /// # Invariant
    ///
    /// Refused here rather than trusted to callers. A head already written makes
    /// this an error, so no code path -- a setting, a skill, a tool, a command --
    /// can express appending another schema. Settings are not context.
    pub fn write_head_once(&self, session_id: i64, tool_set: &ToolSet) -> anyhow::Result<()> {
        // Slot 2 is the head; the migrator moved version 5 sessions there.
        let already = {
            let conn = self.lock();
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id = ?1 AND seq = 2 AND kind = 'tools')",
                params![session_id],
                |r| r.get::<_, bool>(0),
            )?
        };
        if already {
            anyhow::bail!(
                "this session already has a head; a schema is not appendable (context is append and cut only)"
            );
        }
        let payload = serde_json::to_value(tool_set)?;
        let conn = self.lock();
        Self::append_head_conn(&conn, session_id, 2, Kind::Tools, &payload)?;
        Ok(())
    }

    // -- what a stream has said so far -------------------------------------

    /// Records the text of an item still being streamed, and answers the transcript
    /// row the item is written as.
    ///
    /// # Invariant
    ///
    /// Overwritten, not appended: this is a draft, and the row it becomes is written
    /// once when the item finishes (or at the next start, if it never does). The
    /// transcript is append-only; this table is not part of it.
    ///
    /// # Invariant
    ///
    /// The number is reserved on the first write and kept on every rewrite, so the
    /// chunks a reader is drawn and the row that settles them are one row: a front-end
    /// keys a block by it, and a number is never handed out twice. The reservation
    /// counts the session's drafts too, so no row appended meanwhile takes it.
    pub fn save_draft(
        &self,
        session_id: i64,
        item_id: &str,
        step: u64,
        turn: u64,
        part: &str,
        text: &str,
        summary: &str,
    ) -> anyhow::Result<i64> {
        let conn = self.lock();
        let seq: i64 = conn.query_row(
            "INSERT INTO drafts
                 (session_id, item_id, turn, step, seq, part, text, summary, updated_at)
             VALUES (
                ?1,
                ?2,
                ?3,
                ?4,
                -- The first row after the head, or after the last reservation.
                (SELECT MAX(COALESCE((SELECT MAX(seq) FROM messages WHERE session_id = ?1), 5),
                            COALESCE((SELECT MAX(seq) FROM drafts  WHERE session_id = ?1), 5)) + 1),
                ?5,
                ?6,
                ?7,
                ?8
             )
             ON CONFLICT(session_id, item_id, turn, step) DO UPDATE SET
                 text = excluded.text,
                 summary = excluded.summary,
                 part = excluded.part,
                 updated_at = excluded.updated_at
             RETURNING seq",
            params![
                session_id,
                item_id,
                turn as i64,
                step as i64,
                part,
                text,
                summary,
                now_millis()
            ],
            |row| row.get(0),
        )?;
        Ok(seq)
    }

    /// Forgets an item's draft: its finished row is the record now.
    pub fn drop_draft(
        &self,
        session_id: i64,
        item_id: &str,
        turn: u64,
        step: u64,
    ) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "DELETE FROM drafts
              WHERE session_id = ?1 AND item_id = ?2 AND turn = ?3 AND step = ?4",
            params![session_id, item_id, turn as i64, step as i64],
        )?;
        Ok(())
    }

    /// Forgets every draft of `session`: a new step's stream is new items.
    pub fn drop_drafts(&self, session_id: i64) -> anyhow::Result<usize> {
        let conn = self.lock();
        Ok(conn.execute(
            "DELETE FROM drafts WHERE session_id = ?1",
            params![session_id],
        )?)
    }

    /// The sessions a startup draft repair can change.
    ///
    /// # Invariant
    ///
    /// Asked from the draft table itself, not from a list of every session: a clean
    /// home has no drafts, so startup does not materialize session rows or count their
    /// transcripts just to discover that there is nothing to settle.
    pub fn sessions_with_drafts(&self) -> anyhow::Result<Vec<(i64, String)>> {
        self.session_names(
            "SELECT DISTINCT s.id, s.name
               FROM drafts d JOIN sessions s ON s.id = d.session_id
              ORDER BY s.name",
        )
    }

    /// The sessions whose newest step a startup call repair can change.
    ///
    /// # Invariant
    ///
    /// The candidate query is the same latest-step rule as `open_calls`, expressed
    /// once for the whole home. Historical unmatched calls outside that step do not
    /// make every start visit every session, and a clean transcript is one indexed
    /// query rather than one query per session.
    pub fn sessions_with_open_calls(&self) -> anyhow::Result<Vec<(i64, String)>> {
        self.session_names(
            "SELECT s.id, s.name
               FROM sessions s
              WHERE EXISTS (
                    SELECT 1
                      FROM messages c
                     WHERE c.session_id = s.id
                       AND c.kind = 'tool_call'
                       AND c.call_id IS NOT NULL
                       AND c.turn = (
                           SELECT turn FROM messages
                            WHERE session_id = s.id AND turn IS NOT NULL AND step IS NOT NULL
                            ORDER BY seq DESC LIMIT 1)
                       AND c.step = (
                           SELECT step FROM messages
                            WHERE session_id = s.id AND turn IS NOT NULL AND step IS NOT NULL
                            ORDER BY seq DESC LIMIT 1)
                       AND NOT EXISTS (
                           SELECT 1 FROM messages r
                            WHERE r.session_id = c.session_id AND r.kind = 'tool_result'
                              AND r.call_id = c.call_id))
              ORDER BY s.name",
        )
    }

    /// Session ids and names a candidate query returned.
    fn session_names(&self, query: &str) -> anyhow::Result<Vec<(i64, String)>> {
        let conn = self.lock();
        let mut statement = conn.prepare(query)?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Appends a row for every draft a stopped process left behind, and clears them.
    ///
    /// # Invariant
    ///
    /// The text is stored as it stood, `interrupted: true`, and in the order the
    /// drafts were reserved (a draft written before numbers were kept follows the
    /// numbered ones, so it cannot take a number one of them is owed). Half a message
    /// is what the reader was shown, and a transcript that dropped it would say the
    /// model said nothing at all.
    ///
    /// # Invariant
    ///
    /// A draft that reserved a number is written at it: the reader keyed its block by
    /// that number, and a row beside it would be the same words twice.
    pub fn settle_drafts(&self, session_id: i64) -> anyhow::Result<usize> {
        let pending: Vec<(String, i64, u64, String, String, String)> = {
            let conn = self.lock();
            let mut stmt = conn.prepare(
                "SELECT item_id, seq, turn, part, text, summary FROM drafts
                  WHERE session_id = ?1 AND (text <> '' OR summary <> '')
                  ORDER BY (seq = 0), seq, updated_at, item_id",
            )?;
            let rows = stmt.query_map(params![session_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };
        let mut settled = 0;
        for (item_id, at, turn, part, text, summary) in pending {
            if self.settle_draft_row(session_id, at, &item_id, turn, &part, &text, &summary)? {
                settled += 1;
            }
        }
        self.drop_drafts(session_id)?;
        Ok(settled)
    }

    /// The one way a draft becomes a row, at the number it reserved.
    fn settle_draft_row(
        &self,
        session_id: i64,
        at: i64,
        item_id: &str,
        turn: u64,
        part: &str,
        text: &str,
        summary: &str,
    ) -> anyhow::Result<bool> {
        if text.trim().is_empty() && summary.trim().is_empty() {
            return Ok(false);
        }
        let Some((kind, payload)) = draft_row(part, item_id, turn, text, summary) else {
            return Ok(false);
        };
        let written = match (at > 0).then_some(at) {
            Some(at) => self.append_message_at(session_id, at, kind, &payload),
            None => self.append_message(session_id, kind, &payload).map(|_| ()),
        };
        if let Err(e) = written {
            // The row's number is gone from the table (or was never reserved):
            // kept at the end is still better than lost.
            tracing::warn!(
                session = session_id, seq = at, error = %e,
                "a draft's reserved row could not be written; appending it"
            );
            self.append_message(session_id, kind, &payload)?;
        }
        Ok(true)
    }

    /// The calls the step this session stops in left unanswered.
    ///
    /// # Invariant
    ///
    /// Read from the rows' own `(turn, step)`: a turn answers its calls before it
    /// ends, so the newest step in the transcript names the only one that can still
    /// be half-written. A call there with no result naming it is what a provider
    /// refuses to continue. Rows written before these were columns are settled by
    /// [`seal_calls`] on the open that adds them.
    ///
    /// # Invariant
    ///
    /// The newest step is the row `seq` puts last, never the largest `(turn, step)`:
    /// a turn number is counted in memory from one at every start, so a transcript
    /// that outlived a run holds numbers that go backwards. Read by number, this
    /// asked about the wrong step in exactly the transcripts it exists for -- the
    /// ones a dead run left behind.
    pub fn open_calls(&self, session_id: i64) -> anyhow::Result<Vec<(String, serde_json::Value)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT c.call_id, c.display FROM messages c
               JOIN (SELECT turn, step FROM messages
                      WHERE session_id = ?1 AND turn IS NOT NULL AND step IS NOT NULL
                      ORDER BY seq DESC LIMIT 1) last
                 ON c.turn = last.turn AND c.step = last.step
              WHERE c.session_id = ?1 AND c.kind = 'tool_call' AND c.call_id IS NOT NULL
                AND NOT EXISTS (
                    SELECT 1 FROM messages r
                     WHERE r.session_id = c.session_id AND r.kind = 'tool_result'
                       AND r.call_id = c.call_id)
              ORDER BY c.seq",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (call_id, display) = row?;
            out.push((call_id, serde_json::from_str(&display).unwrap_or_default()));
        }
        Ok(out)
    }

    /// Answers a call nothing answered: what the tool that died is said to have done.
    ///
    /// # Invariant
    ///
    /// Appended, never rewritten, and written once: a second pass finds the result it
    /// wrote and leaves the row alone. That is what makes this safe to run at every
    /// start rather than only after a crash the last run knew about.
    pub fn answer_open_calls(&self, session_id: i64) -> anyhow::Result<usize> {
        let open = self.open_calls(session_id)?;
        for (call_id, call) in &open {
            let payload = interrupted_result(call_id, call);
            self.append_message(session_id, Kind::ToolResult, &payload)?;
            self.finish_tool_call(session_id, call_id, &interrupted_call(), "cancelled")?;
        }
        Ok(open.len())
    }

    /// The text of every message waiting in the inbox, oldest first.
    pub fn queued_texts(&self, session: &str) -> anyhow::Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT payload FROM pending_tasks WHERE session = ?1 AND kind = 'inject' ORDER BY id",
        )?;
        let rows = stmt.query_map(params![session], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let value: serde_json::Value = serde_json::from_str(&row?).unwrap_or_default();
            if let Some(text) = value.get("message").and_then(|m| m.as_str()) {
                out.push(text.to_string());
            }
        }
        Ok(out)
    }

    /// Adds one measurement: `chars` written, `tokens` the provider counted for it.
    pub fn note_token_ratio(&self, model: &str, chars: u64, tokens: u64) -> anyhow::Result<()> {
        self.lock().execute(
            "INSERT INTO token_ratio (model, chars, tokens) VALUES (?1, ?2, ?3)
             ON CONFLICT(model) DO UPDATE SET chars = chars + excluded.chars,
                                              tokens = tokens + excluded.tokens",
            params![model, chars as i64, tokens as i64],
        )?;
        Ok(())
    }

    /// How many tokens a character is worth on `model`, from what was measured.
    ///
    /// # Invariant
    ///
    /// A model nobody has measured falls back to [`CHARS_PER_TOKEN`], which claims
    /// nothing about this provider: it only has to be close enough that a plan is not
    /// made of zeros.
    pub fn token_ratio(&self, model: &str) -> f64 {
        let row: Option<(i64, i64)> = self
            .lock()
            .query_row(
                "SELECT chars, tokens FROM token_ratio WHERE model = ?1",
                params![model],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        match row {
            Some((chars, tokens)) if chars > 0 && tokens > 0 => tokens as f64 / chars as f64,
            _ => 1.0 / CHARS_PER_TOKEN,
        }
    }

    /// This session's longest wait for a provider's answer, in milliseconds.
    ///
    /// `None` is a session nothing has measured yet.
    pub fn answer_headers_ms(&self, id: i64) -> Option<u64> {
        let row: Option<Option<i64>> = self
            .lock()
            .query_row(
                "SELECT answer_headers_ms FROM sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .unwrap_or(None);
        row.flatten().and_then(|ms| u64::try_from(ms).ok())
    }

    /// Records one attempt's wait, keeping the longest.
    ///
    /// # Invariant
    ///
    /// Written with `MAX`, so a fast attempt cannot lower it: the record answers
    /// "what is the worst this provider has needed", and one quiet request must not
    /// forget a slow one. The next attempt's timeout is built from it.
    /// See `docs/notes/server-llm.md`.
    pub fn note_answer_headers_ms(&self, id: i64, ms: u64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions
                SET answer_headers_ms = MAX(COALESCE(answer_headers_ms, 0), ?2)
              WHERE id = ?1",
            params![id, i64::try_from(ms).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// The orderings `owner` has already emitted, as `prefix_cache` records them.
    ///
    /// # Invariant
    ///
    /// `owner` is the unit whose requests share bytes -- a session's directory -- not a
    /// session: two sessions sending the same head must plan from the same orderings or
    /// their heads differ. See `docs/notes/server-prefix-cache.md`.
    pub fn prefix_layout(
        &self,
        owner: &str,
    ) -> anyhow::Result<Option<crate::prefix_cache::Layout>> {
        let row: Option<String> = {
            let conn = self.lock();
            conn.query_row(
                "SELECT layout FROM prefix_layout WHERE owner = ?1",
                params![owner],
                |row| row.get(0),
            )
            .optional()?
        };
        let Some(text) = row else { return Ok(None) };
        match serde_json::from_str::<crate::prefix_cache::Layout>(&text) {
            // Both lookups are derived: reading the row is what rebuilds them.
            Ok(mut layout) => {
                layout.reindex();
                Ok(Some(layout))
            }
            Err(e) => {
                tracing::warn!(error = %e, "the stored prefix layout is not readable");
                Ok(None)
            }
        }
    }

    /// Replaces what is stored, so the next start plans from what this one learnt.
    pub fn save_prefix_layout(
        &self,
        owner: &str,
        layout: &crate::prefix_cache::Layout,
    ) -> anyhow::Result<()> {
        let text = serde_json::to_string(layout)?;
        self.lock().execute(
            "INSERT INTO prefix_layout (owner, layout) VALUES (?1, ?2)
             ON CONFLICT(owner) DO UPDATE SET layout = excluded.layout",
            params![owner, text],
        )?;
        Ok(())
    }

    /// Every operator message this session has stored, oldest first.
    pub fn user_texts(&self, session_id: i64) -> anyhow::Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT display FROM messages WHERE session_id = ?1 AND kind = 'text' ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![session_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let value: serde_json::Value = serde_json::from_str(&row?).unwrap_or_default();
            if value.get("role").and_then(|r| r.as_str()) != Some("user") {
                continue;
            }
            if let Some(text) = value.get("text").and_then(|t| t.as_str()) {
                out.push(text.to_string());
            }
        }
        Ok(out)
    }

    /// The provider measurement and durable request state used at a step boundary.
    ///
    /// # Invariant
    ///
    /// Growth is counted on the tape, not on the visible set: a mask changes the view and
    /// never the tape, so a mask cannot put the tape behind the checkpoint it follows.
    pub fn live_compact_measurement(
        &self,
        session_id: i64,
    ) -> anyhow::Result<crate::live_compact::Measurement> {
        let conn = self.lock();
        let row = conn.query_row(
            "SELECT COALESCE(tape_tokens, context_tokens), live_compact_baseline_tokens,
                    live_compact_interval_effective, context_generation
             FROM sessions WHERE id = ?1",
            params![session_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )?;
        Ok(crate::live_compact::Measurement {
            tokens: row.0.max(0) as u64,
            baseline_tokens: row.1.map(|tokens| tokens.max(0) as u64),
            interval: row.2.map(|tokens| tokens.max(0) as u64),
            generation: row.3.max(0) as u64,
        })
    }

    /// Records the first provider measurement for the current checkpoint.
    pub fn set_live_compact_baseline(
        &self,
        session_id: i64,
        generation: u64,
        input_tokens: u64,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET live_compact_baseline_tokens = ?1
             WHERE id = ?2 AND context_generation = ?3
               AND live_compact_origin_seq IS NOT NULL
               AND live_compact_baseline_tokens IS NULL",
            params![input_tokens as i64, session_id, generation as i64],
        )?;
        Ok(())
    }

    /// Queues one ask, unless one is already waiting to be delivered.
    ///
    /// # Invariant
    ///
    /// The interval the ask raises rides in the payload, so a task the step boundary
    /// drops leaves the interval where it was: only a delivered ask may raise it.
    pub fn request_live_compact(
        &self,
        session_id: i64,
        session: &str,
        generation: u64,
        message: &str,
        next_interval: u64,
        mode: crate::live_compact::CompactMode,
    ) -> anyhow::Result<bool> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let queued = tx.execute(
            "INSERT INTO pending_tasks (session, kind, payload, created_at)
             SELECT ?1, 'inject', ?2, ?3
              WHERE EXISTS (SELECT 1 FROM sessions
                             WHERE id = ?4 AND context_generation = ?5
                               AND live_compact_origin_seq IS NOT NULL
                               AND live_compact_baseline_tokens IS NOT NULL)
                AND NOT EXISTS (SELECT 1 FROM pending_tasks
                                 WHERE session = ?1 AND kind = 'inject'
                                   AND json_extract(payload, '$.live_compact') IS NOT NULL)",
            params![
                session,
                serde_json::to_string(&json!({
                    "session": session,
                    "message": message,
                    "live_compact": {
                        "generation": generation,
                        "next_interval": next_interval,
                        "mode": mode.as_str(),
                    },
                }))?,
                now_millis(),
                session_id,
                generation as i64
            ],
        )?;
        tx.commit()?;
        Ok(queued > 0)
    }

    /// Opens live compaction: where the plan finished, or where the session
    /// switched the feature on.
    ///
    /// # Invariant
    ///
    /// Only the first call opens it: the origin is the permanent prefix, so a session
    /// switched off and on keeps the boundary it had. The baseline is the last
    /// persisted measurement, and a zero stays NULL for the usage write to fill.
    /// See `docs/notes/server-live-compact.md`.
    pub fn start_live_compact(&self, session_id: i64) -> anyhow::Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let context_tokens: i64 = tx.query_row(
            "SELECT context_tokens FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        // SPEC: the origin ends a step, never a call. `docs/notes/server-live-compact.md`.
        let origin: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM messages
              WHERE session_id = ?1 AND kind <> 'tool_call'",
            params![session_id],
            |row| row.get(0),
        )?;
        // Zero rows is a session that has not spoken: nothing is held back.
        tx.execute(
            "UPDATE sessions SET live_compact_origin_seq = ?2,
                    live_compact_baseline_tokens = CASE WHEN ?3 > 0 THEN ?3 ELSE NULL END
             WHERE id = ?1 AND live_compact_origin_seq IS NULL",
            params![session_id, origin, context_tokens],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Commits the checkpoint a `live_compact` call describes, as the transcript
    /// stands now.
    ///
    /// # Invariant
    ///
    /// The segment is read here, not when the ask was queued: the summary is the
    /// agent's words, and what it replaces is whatever the transcript says at the
    /// call. A call with nothing to fold answers so and appends nothing -- an error
    /// would invite the retry loop that pays for the same head twice. See
    /// `docs/notes/server-live-compact.md`.
    pub fn append_live_compact_result(
        &self,
        session_id: i64,
        call_id: &str,
        content: &serde_json::Value,
    ) -> anyhow::Result<crate::live_compact::Commit> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let (call_seq, call_display, call_turn, call_step) = tx.query_row(
            "SELECT seq, display, turn, step FROM messages
             WHERE session_id = ?1 AND kind = 'tool_call' AND call_id = ?2
             ORDER BY seq DESC LIMIT 1",
            params![session_id, call_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            },
        )?;
        let call: serde_json::Value = serde_json::from_str(&call_display)?;
        let call = crate::memory::unwrap_call(
            call,
            call_id,
            crate::tools::live_compact::LIVE_COMPACT_TOOL,
        )?;
        let bounds = crate::live_compact::bounds(&tx, session_id)?;
        let Some(segment_after_seq) = bounds.segment_after else {
            return Ok(crate::live_compact::Commit::Nothing(
                "No compaction checkpoint has been opened for this session: nothing was \
                 compacted, and the history is untouched."
                    .to_string(),
            ));
        };
        let Some(round) = crate::live_compact::ordinary_round(&tx, session_id, segment_after_seq)?
        else {
            return Ok(crate::live_compact::Commit::Nothing(
                "No completed tool round since the last checkpoint: nothing was compacted, \
                 and the history is untouched. Ask again once a step's calls have all \
                 returned."
                    .to_string(),
            ));
        };
        let (current_generation, context_tokens) = tx.query_row(
            "SELECT context_generation, context_tokens FROM sessions WHERE id = ?1",
            params![session_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )?;
        // What the summary answers: an ask newer than the last checkpoint, or the call.
        let asked: Option<i64> = tx.query_row(
            "SELECT MAX(seq) FROM messages
              WHERE session_id = ?1 AND kind = ?2 AND seq > ?3",
            params![
                session_id,
                crate::live_compact::REQUEST_KIND,
                bounds.last_result_seq.unwrap_or(0)
            ],
            |row| row.get(0),
        )?;

        // The reasoning this step reached the call by, plus the call and its result:
        // rows a later checkpoint still has to send.
        let mut statement = tx.prepare(
            "SELECT seq FROM messages
             WHERE session_id = ?1 AND kind = 'reasoning'
               AND seq > ?2 AND seq < ?3 AND turn IS ?4 AND step IS ?5
             ORDER BY seq",
        )?;
        let rows = statement.query_map(
            params![
                session_id,
                segment_after_seq,
                call_seq,
                call_turn,
                call_step
            ],
            |row| row.get::<_, i64>(0),
        )?;
        let mut artifacts = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        artifacts.push(call_seq);

        let result_seq = Self::append_message_conn(&tx, session_id, Kind::ToolResult, content)?;
        tx.execute(
            "INSERT INTO live_compact_checkpoints
             (session_id, segment_after_seq, request_seq, round_start_seq,
              cutoff_seq, result_seq, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session_id,
                segment_after_seq,
                asked.unwrap_or(call_seq),
                round.start_seq,
                round.cutoff_seq,
                result_seq,
                now_millis()
            ],
        )?;
        let checkpoint_id = tx.last_insert_rowid();
        artifacts.push(result_seq);
        for message_seq in artifacts {
            tx.execute(
                "INSERT INTO live_compact_artifacts (session_id, message_seq, checkpoint_id)
                 VALUES (?1, ?2, ?3)",
                params![session_id, message_seq, checkpoint_id],
            )?;
        }

        // `next` is cut at the next round; only `settled` accumulates.
        // See `docs/notes/server-live-compact.md`.
        let next = call
            .get("next")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let continue_turn = call
            .get("continue")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        // `next` is a user turn: in the model's voice it would be a half step.
        // See `docs/notes/server-live-compact.md`.
        if !next.is_empty() {
            Self::append_message_conn(
                &tx,
                session_id,
                Kind::Inject,
                &serde_json::json!({"role": "user", "text": next}),
            )?;
        }

        // The interval, the baseline and the rates all measured the replaced transcript.
        tx.execute(
            "UPDATE sessions SET live_compact_baseline_tokens = NULL,
                    live_compact_interval_effective = NULL,
                    context_tokens = 0, tape_tokens = NULL, cached_tokens = NULL,
                    tps = NULL, ttft_ms = NULL
             WHERE id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "UPDATE memory_state SET unmasked_tokens = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        // Zero context needs an explicit +1; the trigger covers the rest.
        if context_tokens == 0 {
            tx.execute(
                "UPDATE sessions SET context_generation = context_generation + 1 WHERE id = ?1",
                params![session_id],
            )?;
        }
        tx.commit()?;
        Ok(crate::live_compact::Commit::Checkpointed(
            crate::live_compact::Committed {
                checkpoint_id,
                result_seq,
                generation: (current_generation.max(0) as u64).saturating_add(1),
                continue_turn,
            },
        ))
    }

    /// The transcript a request reads, closed at the row that exists right now.
    pub fn request_source(
        &self,
        session_id: i64,
        mode: crate::live_compact::CompactMode,
    ) -> anyhow::Result<crate::llm::RequestSource> {
        let upto_seq = self.last_seq(session_id)?;
        let memory = match mode {
            crate::live_compact::CompactMode::Mask => Some(self.memory_view(session_id, upto_seq)?),
            crate::live_compact::CompactMode::Cut => None,
        };
        Ok(crate::llm::RequestSource {
            db_path: self.path.clone(),
            session_id,
            upto_seq,
            store: self.clone(),
            memory,
        })
    }

    /// Whether the model has something to answer at the end of the transcript.
    ///
    /// # Invariant
    ///
    /// Read from the row's own wire item, never from a list of kinds: the tail is half a
    /// step exactly when it is the model's own words -- a thought or an answer a stop cut
    /// short -- and a request cannot answer itself. Tool output, an error and a harness
    /// mark are what it answers, so they end a whole step. See `docs/notes/server-store.md`.
    pub fn answerable_tail(&self, session_id: i64) -> anyhow::Result<bool> {
        let conn = self.lock();
        let found: Option<(String, String)> = conn
            .query_row(
                "SELECT kind, content FROM messages
                  WHERE session_id = ?1 AND content IS NOT NULL
                  ORDER BY seq DESC LIMIT 1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((kind, content)) = found else {
            // Nothing has been sent yet: the request opens on the operator's own line.
            return Ok(true);
        };
        let value: serde_json::Value =
            serde_json::from_str(&content).unwrap_or(serde_json::Value::Null);
        let said_by_model = match Kind::parse(&kind) {
            Some(Kind::Reasoning) => true,
            Some(Kind::Text | Kind::Inject) => {
                value.get("role").and_then(|role| role.as_str()) == Some("assistant")
            }
            _ => false,
        };
        Ok(!said_by_model)
    }

    // -- tool calls --------------------------------------------------------

    pub fn start_tool_call(
        &self,
        session_id: i64,
        call_id: &str,
        name: &str,
        arguments: &str,
        started_at: i64,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "INSERT INTO tool_calls (session_id, call_id, name, arguments, status, started_at)
             VALUES (?1, ?2, ?3, ?4, 'running', ?5)",
            params![session_id, call_id, name, arguments, started_at],
        )?;
        Ok(())
    }

    pub fn finish_tool_call(
        &self,
        session_id: i64,
        call_id: &str,
        output: &str,
        status: &str,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE tool_calls SET output = ?1, status = ?2, finished_at = ?3
             WHERE session_id = ?4 AND call_id = ?5",
            params![output, status, now_millis(), session_id, call_id],
        )?;
        Ok(())
    }

    /// The output and status of a result row a command stored itself, by seq.
    pub fn stored_tool_result(&self, session_id: i64, seq: i64) -> anyhow::Result<(String, bool)> {
        let display: String = self.lock().query_row(
            "SELECT display FROM messages
             WHERE session_id = ?1 AND seq = ?2 AND kind = 'tool_result'",
            params![session_id, seq],
            |row| row.get(0),
        )?;
        let value: serde_json::Value = serde_json::from_str(&display)?;
        let output = value
            .get("output")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let ok = value
            .get("ok")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        Ok((output, ok))
    }

    // -- event log ---------------------------------------------------------

    /// The event as the log now holds it, or nothing when it could not be written.
    ///
    /// # Invariant
    ///
    /// A caller that wants to *announce* a row needs the row's own id and stamp,
    /// not a guess: the id is what a subscriber resumes from, and a number
    /// invented here would be a cursor into the wrong place.
    /// The chance a warm prefix was gone, measured from this home's own answers.
    ///
    /// # Invariant
    ///
    /// A row counts only when it carries a hit ratio against a non-zero expected
    /// prefix: a first request has nothing to hit, so it says nothing about a
    /// provider dropping a cache. `None` is no such row yet.
    pub fn cache_hit_posterior(&self, model: &str) -> anyhow::Result<Option<f64>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT AVG(1.0 - json_extract(payload, '$.hit_ratio')) FROM events \
             WHERE kind = 'usage' AND json_extract(payload, '$.model') = ?1 \
             AND json_extract(payload, '$.hit_ratio') IS NOT NULL \
             AND json_extract(payload, '$.expected') > 0",
        )?;
        Ok(statement.query_row(params![model], |row| row.get::<_, Option<f64>>(0))?)
    }

    /// When this session last completed, in millis. See `server-prefix-cache.md`.
    pub fn last_usage_at(&self, session_id: i64) -> anyhow::Result<Option<i64>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT MAX(created_at) FROM events WHERE session_id = ?1 AND kind = 'usage'",
        )?;
        Ok(statement.query_row(params![session_id], |row| row.get::<_, Option<i64>>(0))?)
    }

    pub fn append_event_row(
        &self,
        session_id: Option<i64>,
        kind: &str,
        payload: &serde_json::Value,
    ) -> anyhow::Result<EventRow> {
        self.append_event_inner(session_id, kind, payload)
    }

    fn append_event_inner(
        &self,
        session_id: Option<i64>,
        kind: &str,
        payload: &serde_json::Value,
    ) -> anyhow::Result<EventRow> {
        let conn = self.lock();
        let seq: i64 = conn
            .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM events", [], |r| {
                r.get(0)
            })
            .unwrap_or(1);
        let at = now_millis();
        let payload = serde_json::to_string(payload)?;
        conn.execute(
            "INSERT INTO events (session_id, seq, kind, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, seq, kind, payload.clone(), at],
        )?;
        Ok(EventRow {
            id: conn.last_insert_rowid(),
            seq,
            session_id,
            kind: kind.to_string(),
            payload,
            created_at: at,
        })
    }

    /// Log rows after a cursor, oldest first, as the log keeps them.
    ///
    /// # Invariant
    ///
    /// `after` is exclusive and is the log's `id`, never `seq`: the id is monotonic over
    /// the table where `seq` is per session, and a filter is applied on the way out.
    pub fn events_after(
        &self,
        after: i64,
        kind: Option<&str>,
        session: Option<i64>,
        limit: u32,
    ) -> anyhow::Result<Vec<EventRow>> {
        let conn = self.lock();
        // Optional OR filters hide columns from SQLite's planner. Name only
        // stated filters so monitor sweeps seek their kind.
        let mut sql = String::from(
            "SELECT id, seq, session_id, kind, payload, created_at FROM events WHERE id > ?",
        );
        let mut values = vec![rusqlite::types::Value::Integer(after)];
        if let Some(kind) = kind {
            sql.push_str(" AND kind = ?");
            values.push(rusqlite::types::Value::Text(kind.to_string()));
        }
        if let Some(session) = session {
            sql.push_str(" AND session_id = ?");
            values.push(rusqlite::types::Value::Integer(session));
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        values.push(rusqlite::types::Value::Integer(i64::from(limit)));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |r| {
                Ok(EventRow {
                    id: r.get(0)?,
                    seq: r.get(1)?,
                    session_id: r.get(2)?,
                    kind: r.get(3)?,
                    payload: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -- pending tasks ------------------------------------------------------

    /// Records work that has started but not finished, before it runs.
    ///
    /// # Invariant
    ///
    /// The row is written before the work runs and deleted once it completes, so
    /// the table always holds what the next start owes.
    pub fn add_pending_task(
        &self,
        session: &str,
        kind: &str,
        payload: &serde_json::Value,
    ) -> anyhow::Result<i64> {
        let now = now_millis();
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO pending_tasks (session, kind, payload, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![session, kind, serde_json::to_string(payload)?, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Forgets what an ended lineage recorded about live compact.
    ///
    /// # Invariant
    ///
    /// A checkpoint, an artifact and the origin are seqs of a transcript that no
    /// longer exists: kept, the next segment is measured against rows that were cut.
    /// Only a writer that knows a lineage ended calls this -- the "rows but no `text`"
    /// boundary below, and [`Store::write_first_prompt`].
    fn reset_live_compact_lineage(
        tx: &rusqlite::Transaction<'_>,
        session_id: i64,
    ) -> anyhow::Result<()> {
        tx.execute(
            "DELETE FROM live_compact_artifacts WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "DELETE FROM live_compact_checkpoints WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "UPDATE sessions SET live_compact_origin_seq = NULL,
                    live_compact_baseline_tokens = NULL,
                    live_compact_interval_effective = NULL
             WHERE id = ?1",
            params![session_id],
        )?;
        Ok(())
    }

    /// The boundary every user-role row lands on, wherever it arrived from.
    ///
    /// # Invariant
    ///
    /// The reset keys on "rows but no `text` row": an emptied session whose inbox
    /// row landed before its note is not the lineage the note opens. A fresh session
    /// has no rows, so its checkpoint stands. The reset lives here, not on
    /// `begin_turn`.
    fn append_user_conn(
        &self,
        tx: &rusqlite::Transaction<'_>,
        session_id: i64,
        expanded: &crate::meta::Expanded,
        kind: Kind,
    ) -> anyhow::Result<i64> {
        // Emptied: rows but no `text` one. Fresh: no rows, so its checkpoint stands.
        let no_text = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE session_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM messages
                                  WHERE session_id = ?1 AND kind = 'text')",
            params![session_id],
            |row| row.get::<_, bool>(0),
        )?;
        if no_text {
            // No text row survives: whatever stood before is not this lineage's history.
            Self::reset_live_compact_lineage(tx, session_id)?;
        }
        // No origin opens here: plan finish is the only door (server-live-compact.md).
        Ok(Self::append_message_conn(
            tx,
            session_id,
            kind,
            &user_row(expanded),
        )?)
    }

    /// Accepts an idle session's first message and its turn obligation together.
    ///
    /// # Invariant
    ///
    /// Answers the task and the rows it wrote, in the order they landed: the caller
    /// publishes them before it announces where the transcript now ends. See
    /// `docs/notes/server-store.md`.
    pub fn begin_turn(
        &self,
        session_id: i64,
        session: &str,
        expanded: &crate::meta::Expanded,
    ) -> anyhow::Result<(i64, OperatorRows)> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO pending_tasks (session, kind, payload, created_at)
             VALUES (?1, 'turn', ?2, ?3)",
            params![
                session,
                serde_json::to_string(&json!({"session": session}))?,
                now_millis()
            ],
        )?;
        let id = tx.last_insert_rowid();
        let seq = self.append_user_conn(&tx, session_id, expanded, Kind::Text)?;
        tx.commit()?;
        Ok((
            id,
            OperatorRows {
                lines: vec![OperatorLine {
                    text: expanded.text.clone(),
                    injected: false,
                }],
                seq,
            },
        ))
    }

    /// Writes a user row into a session's context without opening a turn.
    ///
    /// # Invariant
    ///
    /// `continue=false` is context only: the row lands where a user message
    /// would, and the caller decides what runs next. No turn row is written.
    pub fn append_context(
        &self,
        session_id: i64,
        expanded: &crate::meta::Expanded,
        first_prompt: bool,
    ) -> anyhow::Result<OperatorRows> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let kind = if first_prompt {
            Kind::Text
        } else {
            Kind::Inject
        };
        let seq = self.append_user_conn(&tx, session_id, expanded, kind)?;
        tx.commit()?;
        Ok(OperatorRows {
            lines: vec![OperatorLine {
                text: expanded.text.clone(),
                injected: !first_prompt,
            }],
            seq,
        })
    }

    /// Writes a first prompt into a session the running turn just emptied.
    ///
    /// # Invariant
    ///
    /// The caller saw an empty transcript with a turn still running, so this row cannot
    /// land between a call and its result, and it is the root of the head the next
    /// request stamps: a `text` row written now, never an inbox row behind a message
    /// queued against the transcript that was cut. See `docs/notes/server-handover.md`.
    pub fn write_first_prompt(
        &self,
        session_id: i64,
        expanded: &crate::meta::Expanded,
    ) -> anyhow::Result<OperatorRows> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        Self::reset_live_compact_lineage(&tx, session_id)?;
        let seq = self.append_user_conn(&tx, session_id, expanded, Kind::Text)?;
        tx.commit()?;
        Ok(OperatorRows {
            lines: vec![OperatorLine {
                text: expanded.text.clone(),
                injected: false,
            }],
            seq,
        })
    }

    /// The newest copy this home holds for `path`, and the type it was read as.
    ///
    /// # Invariant
    ///
    /// The newest row answers, not the oldest: a rewritten file mints a new copy, so a
    /// lookup that walked back would offer a picture nothing was sent with.
    pub fn picture_of(&self, path: &str) -> Option<(i64, String)> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, media_type FROM pictures WHERE path = ?1 ORDER BY id DESC LIMIT 1",
            params![path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()?
    }

    /// Records one picture copy, returning the id a message names it by.
    pub fn add_picture(&self, path: &str, media_type: &str) -> anyhow::Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO pictures (path, media_type) VALUES (?1, ?2)",
            params![path, media_type],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The media type one copy was stored with: an id's own row, not the path's newest.
    pub fn picture_media_type(&self, id: i64) -> Option<String> {
        let conn = self.lock();
        conn.query_row(
            "SELECT media_type FROM pictures WHERE id = ?1",
            params![id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()?
    }

    /// Forgets a copy that could not be written, so no row names a missing picture.
    pub fn drop_picture(&self, id: i64) {
        let conn = self.lock();
        if let Err(e) = conn.execute("DELETE FROM pictures WHERE id = ?1", params![id]) {
            tracing::warn!(id, error = %e, "cannot drop a picture copy that was never written");
        }
    }

    /// Delivers the inbox in one transaction: how many, the longest wait, the rows.
    ///
    /// # Invariant
    ///
    /// Answers the operator's lines the same way `begin_turn` does, so the caller
    /// publishes them instead of announcing a position over rows nobody drew.
    pub fn deliver_pending(
        &self,
        session_id: i64,
        session: &str,
        live_compact: bool,
        compact_mode: crate::live_compact::CompactMode,
    ) -> anyhow::Result<(usize, i64, OperatorRows)> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let tasks = {
            let mut stmt = tx.prepare(
                "SELECT id, payload, created_at FROM pending_tasks
                 WHERE session = ?1 AND kind = 'inject' ORDER BY id",
            )?;
            let rows = stmt.query_map(params![session], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut waited = 0;
        let mut delivered = 0;
        // The watermark the caller announces, and the lines it publishes first.
        let mut written = OperatorRows::default();
        for (id, payload, written_at) in tasks {
            let payload: serde_json::Value = serde_json::from_str(&payload)?;
            if let Some(notice) = payload.get("context_notice") {
                let limit = notice
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| anyhow::anyhow!("pending inject {id} has no context limit"))?;
                let generation = notice
                    .get("generation")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| {
                        anyhow::anyhow!("pending inject {id} has no context generation")
                    })?;
                let (tokens, current_generation): (i64, i64) = tx.query_row(
                    "SELECT context_tokens, context_generation FROM sessions WHERE id = ?1",
                    params![session_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                // A notice is advice about a measurement, not an operator's message.
                if (current_generation.max(0) as u64) != generation
                    || (tokens.max(0) as u64) < limit
                {
                    tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
                    continue;
                }
            }

            if payload.get("live_compact").is_some() {
                // The switch is the session's and `live_compact` is the file's, for a
                // session that stated neither.
                let stated: Option<i64> = tx.query_row(
                    "SELECT live_compact FROM sessions WHERE id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )?;
                if !stated.map_or(live_compact, |stated| stated != 0) {
                    tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
                    continue;
                }
            }
            let mut next_interval = None;
            if let Some(request) = payload.get("live_compact") {
                let generation = request
                    .get("generation")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| {
                        anyhow::anyhow!("pending live compact {id} has no generation")
                    })?;
                let requested_mode = request
                    .get("mode")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("cut");
                let requested_mode = crate::live_compact::CompactMode::parse(requested_mode)
                    .ok_or_else(|| {
                        anyhow::anyhow!("pending live compact {id} has an invalid mode")
                    })?;
                let stated_mode: Option<String> = tx.query_row(
                    "SELECT live_compact_mode FROM sessions WHERE id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )?;
                let current_mode = stated_mode
                    .as_deref()
                    .and_then(crate::live_compact::CompactMode::parse)
                    .unwrap_or(compact_mode);
                if current_mode != requested_mode {
                    tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
                    continue;
                }
                let current_generation: i64 = tx.query_row(
                    "SELECT context_generation FROM sessions WHERE id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )?;
                let after = crate::live_compact::bounds(&tx, session_id)?.segment_after;
                let round = match after {
                    Some(after) if (current_generation.max(0) as u64) == generation => {
                        crate::live_compact::ordinary_round(&tx, session_id, after)?
                    }
                    _ => None,
                };
                // An ask the boundary cannot honour is dropped, and the interval stays
                // where it was: only a delivered ask raises it.
                if round.is_none() {
                    tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
                    continue;
                }
                next_interval = Some(
                    request
                        .get("next_interval")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or_else(|| {
                            anyhow::anyhow!("pending live compact {id} has no next interval")
                        })?,
                );
            }

            let expanded = crate::meta::Expanded::from_json(&payload)
                .ok_or_else(|| anyhow::anyhow!("pending inject {id} has no message"))?;
            // A first prompt lands as the `text` row the prompt plan reads.
            let first_prompt = payload
                .get("first_prompt")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            let kind = if first_prompt {
                Kind::Text
            } else {
                Kind::Inject
            };
            written.seq = self.append_user_conn(&tx, session_id, &expanded, kind)?;
            written.lines.push(OperatorLine {
                text: expanded.text.clone(),
                injected: !first_prompt,
            });
            if let Some(next) = next_interval {
                tx.execute(
                    "UPDATE sessions SET live_compact_interval_effective = ?1 WHERE id = ?2",
                    params![i64::try_from(next).unwrap_or(i64::MAX), session_id],
                )?;
                Self::append_message_conn(
                    &tx,
                    session_id,
                    Kind::LiveCompactRequest,
                    &serde_json::json!({}),
                )?;
            }
            tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
            // The oldest wait is the one the operator felt.
            let age = now_millis() - written_at;
            if delivered == 0 || age > waited {
                waited = age;
            }
            delivered += 1;
        }
        tx.commit()?;
        Ok((delivered, waited, written))
    }

    /// Commits the terminal status and the fate of this turn's durable obligations together.
    ///
    /// # Invariant
    ///
    /// It also stamps `ended_at`, the column the session list is ordered by, so
    /// "the turn ended" and "the list may move" are the same commit: a reader
    /// never sees a session that finished while its place still says otherwise.
    pub fn finish_turn(
        &self,
        session_id: i64,
        session: &str,
        tasks: &[i64],
        status: SessionStatus,
        preserve: bool,
    ) -> anyhow::Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET status = ?1, updated_at = ?2, ended_at = ?2 WHERE id = ?3",
            params![status_name(status), now_millis(), session_id],
        )?;
        if status != SessionStatus::Error {
            // Owed nothing here, and the next failure is a new episode.
            tx.execute(
                "UPDATE sessions SET monitor_seq = ?2 WHERE id = ?1",
                params![session_id, now_millis()],
            )?;
            tx.execute(
                "UPDATE sessions
                    SET monitor_seq = COALESCE((SELECT MAX(m.seq) FROM messages m
                                                 WHERE m.session_id = sessions.id), 0)
                  WHERE id = ?1",
                params![session_id],
            )?;
        }
        if !preserve {
            for id in tasks {
                tx.execute(
                    "DELETE FROM pending_tasks WHERE id = ?1 AND session = ?2",
                    params![id, session],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Everything left undone, oldest first.
    pub fn pending_tasks(&self) -> anyhow::Result<Vec<PendingTask>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, kind, payload, created_at FROM pending_tasks ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let payload: String = r.get(3)?;
                Ok(PendingTask {
                    id: r.get(0)?,
                    session: r.get(1)?,
                    kind: r.get(2)?,
                    payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The messages one session has waiting for it, oldest first.
    ///
    /// # Invariant
    ///
    /// Only `inject` rows: a `turn` row is the turn's own obligation, written
    /// before the turn starts and deleted when it finishes, so counting it would
    /// report news on every call of a session that is simply working. A read, not
    /// a delivery -- what a step boundary does with these is `deliver_pending`'s
    /// call. See `docs/notes/server-store.md`.
    pub fn pending_injects_of(&self, session: &str) -> anyhow::Result<Vec<PendingTask>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, kind, payload, created_at FROM pending_tasks
              WHERE session = ?1 AND kind = 'inject' ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![session], |r| {
                let payload: String = r.get(3)?;
                Ok(PendingTask {
                    id: r.get(0)?,
                    session: r.get(1)?,
                    kind: r.get(2)?,
                    payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drops the pending work of one session, i.e. the turn finished.
    pub fn clear_pending_tasks(&self, session: &str) -> anyhow::Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM pending_tasks WHERE session = ?1",
            params![session],
        )?)
    }

    /// Drops everything of one session except the rows of `kind`.
    ///
    /// # Invariant
    ///
    /// The inbox (`inject`) is received input and survives every stop: what a stop
    /// clears is what the session no longer owes, an idle session's leftover `turn`
    /// row. Only a delete, which takes the whole session, clears without an exception.
    pub fn clear_pending_tasks_except(&self, session: &str, kind: &str) -> anyhow::Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM pending_tasks WHERE session = ?1 AND kind <> ?2",
            params![session, kind],
        )?)
    }

    pub fn delete_pending_task(&self, id: i64) -> anyhow::Result<()> {
        self.lock()
            .execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- detached jobs ------------------------------------------------------

    /// Records a process that outlives this run, before the model is told of it.
    pub fn add_detached_job(&self, job: &DetachedRow) -> anyhow::Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO detached_jobs (session, name, shell, job, pid, cmd, log, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                job.session,
                job.name,
                job.shell,
                job.job as i64,
                job.pid,
                job.cmd,
                job.log,
                job.started_at
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Every recorded job, oldest first.
    pub fn detached_jobs(&self) -> anyhow::Result<Vec<DetachedRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, name, shell, job, pid, cmd, log, started_at, noticed
             FROM detached_jobs ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DetachedRow {
                    id: r.get(0)?,
                    session: r.get(1)?,
                    name: r.get(2)?,
                    shell: r.get(3)?,
                    job: r.get::<_, i64>(4)? as u64,
                    pid: r.get(5)?,
                    cmd: r.get(6)?,
                    log: r.get(7)?,
                    started_at: r.get(8)?,
                    noticed: r.get::<_, i64>(9)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Records a channel's name and place; `None` is one the harness itself holds.
    pub fn add_channel(
        &self,
        session: Option<&str>,
        path: &str,
        program: &str,
        remote: Option<&str>,
        // The machine's own spelling: a peer's directory is not a path this one has.
        dir: &str,
        pid: u32,
        // The relay's own pid and start, when this machine started it: a successor cannot
        // adopt what it cannot name.
        relay: Option<(u32, i64)>,
    ) -> anyhow::Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO channels (session, path, program, remote, dir, pid, started_at, \
             relay_pid, relay_started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session,
                path,
                program,
                remote,
                dir,
                i64::from(pid),
                now_millis(),
                relay.map(|(pid, _)| i64::from(pid)),
                relay.map(|(_, at)| at),
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// The row a channel gets before anything on another machine is asked.
    ///
    /// # Invariant
    ///
    /// An empty `dir` is a channel that is *starting*: the name is taken and no peer has
    /// been spoken to. [`Self::record_channel_started`] is what makes it a channel, and
    /// [`Self::set_channel_start_error`] is what a start that failed leaves behind -- so
    /// the name is never held by an attempt that produced nothing.
    pub fn begin_channel(
        &self,
        session: Option<&str>,
        path: &str,
        program: &str,
        remote: Option<&str>,
    ) -> anyhow::Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO channels (session, path, program, remote, dir, pid, started_at) \
             VALUES (?1, ?2, ?3, ?4, '', 0, ?5)",
            params![session, path, program, remote, now_millis()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// What the machine answered: the directory it chose, and the pid it runs.
    ///
    /// # Invariant
    ///
    /// The count is this row's answer to "is it still mine": zero means the name went
    /// while the start was in flight, and what that start put on the peer is nobody's.
    #[must_use]
    pub fn record_channel_started(
        &self,
        id: i64,
        dir: &str,
        pid: u32,
        relay: Option<(u32, i64)>,
    ) -> usize {
        self.lock()
            .execute(
                "UPDATE channels SET dir = ?2, pid = ?3, relay_pid = ?4, relay_started_at = ?5 \
                 WHERE id = ?1",
                params![
                    id,
                    dir,
                    i64::from(pid),
                    relay.map(|(pid, _)| i64::from(pid)),
                    relay.map(|(_, at)| at),
                ],
            )
            .unwrap_or(0)
    }

    /// Why a channel never started, in the words of the network.
    pub fn set_channel_start_error(&self, id: i64, why: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET start_error = ?2 WHERE id = ?1",
            params![id, why],
        )?;
        Ok(())
    }

    /// Every channel a session has: one it started, whose program still runs.
    pub fn channels_of(&self, session: &str) -> anyhow::Result<Vec<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, detached, relay_pid, relay_started_at, start_error
             FROM channels WHERE session = ?1 ORDER BY path",
        )?;
        let rows = stmt
            .query_map(params![session], channel_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every channel, across sessions: what a watcher has to look at.
    ///
    /// # Invariant
    ///
    /// There is no other kind of row: a channel whose program has ended is removed where
    /// the end is seen, so a name never points at a program that is gone.
    pub fn every_channel(&self) -> anyhow::Result<Vec<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, detached, relay_pid, relay_started_at, start_error
             FROM channels ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], channel_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One channel of one session, by the name it is called.
    pub fn channel_of(&self, session: &str, path: &str) -> anyhow::Result<Option<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, detached, relay_pid, relay_started_at, start_error
             FROM channels WHERE session = ?1 AND path = ?2",
        )?;
        let mut rows = stmt.query(params![session, path])?;
        match rows.next()? {
            Some(row) => Ok(Some(channel_row(row)?)),
            None => Ok(None),
        }
    }

    /// One channel by its row id: a language server's is not in a session's namespace.
    pub fn channel_by_id(&self, id: i64) -> anyhow::Result<Option<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, detached, relay_pid, relay_started_at, start_error
             FROM channels WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        match rows.next()? {
            Some(row) => Ok(Some(channel_row(row)?)),
            None => Ok(None),
        }
    }

    /// Where this reader has read to: taking the window is what advances it.
    pub fn set_channel_upto(&self, id: i64, upto: u64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET upto = ?2 WHERE id = ?1",
            params![id, i64::try_from(upto).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// Records that this channel was written to: what a call's `time` is measured
    /// from. See `docs/notes/server-channel.md`.
    pub fn set_channel_wrote(&self, session: &str, path: &str, at: i64) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE channels SET wrote_at = ?3 WHERE session = ?1 AND path = ?2",
            params![session, path, at],
        )?;
        Ok(())
    }

    /// Removes a channel's row, and says whether this was the telling.
    ///
    /// # Invariant
    ///
    /// The row goes with the program: SPEC's channel is a program, so a row outliving it
    /// is a name that answers for a process that is gone. The DELETE is the claim -- two
    /// writers may see one end, and only the one that removed the row may speak of it.
    pub fn claim_channel_end(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self
            .lock()
            .execute("DELETE FROM channels WHERE id = ?1", params![id])?
            > 0)
    }

    /// Records that a caller waits on this channel, and for what.
    pub fn set_channel_wait(&self, session: &str, path: &str, marker: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET wait_marker = ?3 WHERE session = ?1 AND path = ?2",
            params![session, path, marker],
        )?;
        Ok(())
    }

    /// Remembers the marker this write ends its reply with: SPEC's sticky util.
    pub fn set_channel_sentinel(
        &self,
        session: &str,
        path: &str,
        sentinel: &str,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET until_sentinel = ?3 WHERE session = ?1 AND path = ?2",
            params![session, path, sentinel],
        )?;
        Ok(())
    }

    /// Marks every channel of every session as one a `cancel` was asked to keep.
    ///
    /// # Invariant
    ///
    /// A state, not an argument: the flag outlives the stop that wrote it, so a
    /// later stop that asked for nothing spares these too. This is the whole of
    /// SPEC's "make every channel detached" -- a row that carries it is one the next
    /// start may adopt.
    pub fn mark_detached(&self) -> anyhow::Result<usize> {
        Ok(self
            .lock()
            .execute("UPDATE channels SET detached = 1", [])?)
    }

    /// Clears the flag on one channel: the relay was adopted, or the channel ended.
    ///
    /// # Invariant
    ///
    /// Adoption is what clears it, so a second start does not offer the same relay
    /// again. A row that ends takes its flag with it either way.
    pub fn clear_detached(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET detached = 0 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// The channels a start may adopt: a `cancel` marked them, and this is where the
    /// relay's identity lives.
    pub fn detached_channels(&self) -> anyhow::Result<Vec<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, \
             wait_marker, until_sentinel, detached, relay_pid, relay_started_at, start_error
             FROM channels WHERE detached = 1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], channel_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Clears the flag, and says whether this caller cleared it: one delivery, claimed.
    pub fn take_channel_wait(&self, id: i64) -> anyhow::Result<bool> {
        Ok(self.lock().execute(
            "UPDATE channels SET wait_marker = NULL WHERE id = ?1 AND wait_marker IS NOT NULL",
            params![id],
        )? > 0)
    }

    /// Gives a channel another name. The directory does not move: the name is a key
    /// of this table, not a place on disk.
    pub fn rename_channel(&self, session: &str, path: &str, new_path: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET path = ?3 WHERE session = ?1 AND path = ?2",
            params![session, path, new_path],
        )?;
        Ok(())
    }

    /// Forgets one channel: the program is gone and nothing it said is left to read.
    pub fn delete_channel(&self, session: &str, path: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "DELETE FROM channels WHERE session = ?1 AND path = ?2",
            params![session, path],
        )?;
        Ok(())
    }

    /// Records that a session has been told this job ended.
    pub fn note_detached_noticed(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE detached_jobs SET noticed = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn delete_detached_job(&self, id: i64) -> anyhow::Result<()> {
        self.lock()
            .execute("DELETE FROM detached_jobs WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- subscriptions ------------------------------------------------------

    /// Arms one subscription, and answers with the row that is now durable.
    ///
    /// # Invariant
    ///
    /// `created_at` is written and never read: it is when the session asked, which
    /// is what an operator needs to read a home's table by hand.
    pub fn add_subscription(
        &self,
        session: &str,
        name: &str,
        pattern: &str,
        persistent: bool,
        action: Option<crate::subscriptions::Action>,
    ) -> anyhow::Result<SubscriptionRow> {
        let action = match action {
            Some(action) => Some(serde_json::to_string(&action)?),
            None => None,
        };
        let conn = self.lock();
        // One name is one subscription: arming replaces the row it held.
        conn.execute(
            "DELETE FROM subscriptions WHERE session = ?1 AND name = ?2",
            params![session, name],
        )?;
        conn.execute(
            "INSERT INTO subscriptions
                 (session, name, pattern, persistent, action, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![session, name, pattern, persistent, action, now_millis()],
        )?;
        Ok(SubscriptionRow {
            id: conn.last_insert_rowid(),
            session: session.to_string(),
            name: name.to_string(),
            pattern: pattern.to_string(),
            persistent,
            action,
        })
    }

    /// Every armed subscription, oldest first, so a matcher can keep one list.
    pub fn subscriptions(&self) -> anyhow::Result<Vec<SubscriptionRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, name, pattern, persistent, action
             FROM subscriptions ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SubscriptionRow {
                    id: r.get(0)?,
                    session: r.get(1)?,
                    name: r.get(2)?,
                    pattern: r.get(3)?,
                    persistent: r.get(4)?,
                    action: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drops one subscription, whether it fired, expired or was removed.
    pub fn delete_subscription(&self, id: i64) -> anyhow::Result<()> {
        self.lock()
            .execute("DELETE FROM subscriptions WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Drops the named subscription of one session; answers how many rows went.
    pub fn delete_subscription_name(&self, session: &str, name: &str) -> anyhow::Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM subscriptions WHERE session = ?1 AND name = ?2",
            params![session, name],
        )?)
    }

    /// Everything one session asked to be told about; a deleted session owes none.
    pub fn clear_subscriptions(&self, session: &str) -> anyhow::Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM subscriptions WHERE session = ?1",
            params![session],
        )?)
    }

    // -- schedules ---------------------------------------------------------

    /// States one job: writes it, or states the job that id already names again.
    ///
    /// # Invariant
    ///
    /// The id is the job, so this is an upsert and never a second row. `generation` is
    /// bumped by every statement, which is what tells a wait already sleeping for this id
    /// that the row it was armed for is gone; `created_at` stays the first statement's.
    /// The commands are the one column `cmds` holds, so the row is the whole of what a
    /// fire needs.
    pub fn set_schedule(
        &self,
        session: &str,
        id: &str,
        fire_at: i64,
        days: i64,
        action: &crate::subscriptions::Action,
    ) -> anyhow::Result<crate::schedule::ScheduleRow> {
        let cmds = serde_json::to_string(action)?;
        let now = now_millis();
        self.lock().execute(
            "INSERT INTO schedules (id, session, generation, fire_at, days, cmds, \
             created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT (id) DO UPDATE SET session = ?2, generation = generation + 1, \
             fire_at = ?3, days = ?4, cmds = ?5, updated_at = ?6",
            params![id, session, fire_at, days, cmds, now],
        )?;
        self.schedule(id)?
            .ok_or_else(|| anyhow::anyhow!("schedule {id:?} was written and is not there"))
    }

    /// Every job this home holds, the next one due first.
    pub fn schedules(&self) -> anyhow::Result<Vec<crate::schedule::ScheduleRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, generation, fire_at, days, cmds, created_at, updated_at
               FROM schedules ORDER BY fire_at, id",
        )?;
        let rows = stmt
            .query_map([], schedule_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One job, when it is still there.
    pub fn schedule(&self, id: &str) -> anyhow::Result<Option<crate::schedule::ScheduleRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, generation, fire_at, days, cmds, created_at, updated_at
               FROM schedules WHERE id = ?1",
        )?;
        Ok(stmt.query_row(params![id], schedule_row).optional()?)
    }

    /// Moves one job's next fire, when the row still says `generation`; answers whether
    /// it did.
    ///
    /// # Invariant
    ///
    /// The generation is part of the write, not a read before it: a `set_schedule` or a
    /// `del_schedule` that landed while the previous fire ran moves the row on, and this
    /// then changes nothing rather than overwriting the statement that followed it.
    pub fn set_schedule_fire_at(
        &self,
        id: &str,
        generation: i64,
        fire_at: i64,
    ) -> anyhow::Result<bool> {
        let changed = self.lock().execute(
            "UPDATE schedules SET fire_at = ?3, updated_at = ?4
              WHERE id = ?1 AND generation = ?2",
            params![id, generation, fire_at, now_millis()],
        )?;
        Ok(changed > 0)
    }

    /// Retires a one-shot, when the row is still the statement that fired.
    ///
    /// # Invariant
    ///
    /// A one-shot's delete is a fire's write like any other, so it names the generation it
    /// fired for: a job stated again during that fire is a new job and must not go.
    pub fn retire_schedule(&self, id: &str, generation: i64) -> anyhow::Result<bool> {
        let gone = self.lock().execute(
            "DELETE FROM schedules WHERE id = ?1 AND generation = ?2",
            params![id, generation],
        )?;
        Ok(gone > 0)
    }

    /// Drops one job; answers whether there was one to drop.
    pub fn delete_schedule(&self, id: &str) -> anyhow::Result<bool> {
        let gone = self
            .lock()
            .execute("DELETE FROM schedules WHERE id = ?1", params![id])?;
        Ok(gone > 0)
    }

    // -- goals -------------------------------------------------------------

    /// Writes one session's goal, replacing the one it already holds.
    ///
    /// # Invariant
    ///
    /// One row per session, so a second `set_goal` is this update: a table that grew a
    /// row per call would make "which goal is in force" a question the schema answers.
    pub fn set_goal(
        &self,
        session_id: i64,
        prompt: &str,
        state: crate::goal::State,
    ) -> anyhow::Result<()> {
        if prompt.trim().is_empty() {
            anyhow::bail!("a goal needs a prompt");
        }
        let now = now_millis();
        self.lock().execute(
            "INSERT INTO goals (session_id, prompt, state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (session_id) DO UPDATE SET prompt = ?2, state = ?3, updated_at = ?4",
            params![session_id, prompt, state.as_str(), now],
        )?;
        Ok(())
    }

    /// Changes a stored goal's state, and answers whether there was one to change.
    ///
    /// # Invariant
    ///
    /// The prompt is left as written: a state is the switch, and a caller that wanted a
    /// new prompt would be setting a goal, not pausing one.
    pub fn set_goal_state(
        &self,
        session_id: i64,
        state: crate::goal::State,
    ) -> anyhow::Result<bool> {
        let changed = self.lock().execute(
            "UPDATE goals SET state = ?2, updated_at = ?3 WHERE session_id = ?1",
            params![session_id, state.as_str(), now_millis()],
        )?;
        Ok(changed > 0)
    }

    /// One session's goal, when it holds one.
    pub fn goal_of(&self, session_id: i64) -> anyhow::Result<Option<crate::goal::Goal>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.name, g.prompt, g.state, g.updated_at
               FROM goals g JOIN sessions s ON s.id = g.session_id
              WHERE g.session_id = ?1",
        )?;
        let row = stmt.query_row(params![session_id], goal_row).optional()?;
        Ok(row)
    }

    /// Every goal this home holds, the one changed longest ago first.
    pub fn goals(&self) -> anyhow::Result<Vec<crate::goal::Goal>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.name, g.prompt, g.state, g.updated_at
               FROM goals g JOIN sessions s ON s.id = g.session_id
              ORDER BY g.updated_at, s.name",
        )?;
        let rows = stmt
            .query_map([], goal_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drops one session's goal.
    pub fn clear_goal(&self, session_id: i64) -> anyhow::Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM goals WHERE session_id = ?1",
            params![session_id],
        )?)
    }
}

/// One goal row, as both readings of the table map it.
fn goal_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::goal::Goal> {
    Ok(crate::goal::Goal {
        session: row.get(0)?,
        prompt: row.get(1)?,
        state: crate::goal::State::of(row.get::<_, Option<String>>(2)?.as_deref()),
        updated_at: row.get(3)?,
    })
}

/// One scheduled job, as the database keeps it.
fn schedule_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::schedule::ScheduleRow> {
    Ok(crate::schedule::ScheduleRow {
        id: row.get(0)?,
        session: row.get(1)?,
        generation: row.get(2)?,
        fire_at: row.get(3)?,
        days: row.get(4)?,
        cmds: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// What one session asked to be told about, as the database keeps it.
///
/// # Invariant
///
/// The row is the record and the matcher's list is a copy of it: a subscription
/// outlives the process that armed it, so a restart resumes from here rather than
/// from what a previous run happened to hold in memory.
#[derive(Debug, Clone)]
pub struct SubscriptionRow {
    pub id: i64,
    /// Who hears about a match.
    pub session: String,
    /// The name it is armed, re-armed and dropped by.
    pub name: String,
    /// The pattern, as it was typed.
    pub pattern: String,
    /// Whether it stays armed after it fires.
    pub persistent: bool,
    /// The cmd a match runs, as `{"name":…,"args":{…}}`, when it carries one.
    pub action: Option<String>,
}

/// The operator's own lines a transaction wrote, and where the transcript ended.
///
/// # Invariant
///
/// One publisher for both live and replayed rows: `commands::row_event` draws such
/// a row as `ResponsePart::Input`, so a caller publishes these lines and only then
/// announces `seq`. A window reads the announcement as "this row is drawn".
#[derive(Debug, Clone, Default)]
pub struct OperatorRows {
    /// The lines, in the order they landed.
    pub lines: Vec<OperatorLine>,
    /// The seq of the last row this transaction wrote.
    pub seq: i64,
}

/// One line a transaction wrote, and whose words they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorLine {
    pub text: String,
    /// The harness's own words: drawn as its own block, never as the operator's.
    pub injected: bool,
}

/// A row of unfinished work, replayed on the next start.
#[derive(Debug, Clone)]
pub struct PendingTask {
    pub id: i64,
    pub session: String,
    pub kind: String,
    pub payload: serde_json::Value,
}

/// A process started with `bash --detached`.
#[derive(Debug, Clone)]
pub struct DetachedRow {
    pub id: i64,
    pub session: String,
    /// The name this detached bash is addressed by, unique within the session.
    pub name: String,
    /// Which shell's directory it started in; a label, not a handle.
    pub shell: String,
    /// Row order within the session; names the log file, never shown to the model.
    pub job: u64,
    pub pid: i64,
    pub cmd: String,
    /// Where its output is written; survives the job and the server.
    pub log: String,
    pub started_at: i64,
    /// Whether the session was already told this job ended.
    pub noticed: bool,
}

/// One channel: the name it is called by, and what became of its program.
///
/// # Invariant
///
/// `path` is this table's key and `dir` is where the bytes are: the name is not a
/// place on disk, so a rename moves one column and nothing else. See
/// `docs/notes/server-channel.md`.
#[derive(Debug, Clone)]
pub struct ChannelRow {
    pub id: i64,
    /// The session holding it; `None` is a channel the harness itself holds.
    pub session: Option<String>,
    /// The name its owner calls it by; the harness's own name one its server.
    pub path: String,
    /// The program it runs, as it was started: a name, not a path.
    pub program: String,
    /// The machine it runs on, by the name the operator gave it; `None` is this one.
    pub remote: Option<String>,
    pub dir: String,
    pub pid: i64,
    pub started_at: i64,
    /// How far this reader has read: taking the window is what advances it.
    pub upto: u64,
    /// When this channel was last written to; `None` before the first write.
    pub wrote_at: Option<i64>,
    /// What a caller waits for: the marker, `Some("")` for the end alone. `None` is
    /// nobody waiting.
    pub wait_marker: Option<String>,
    /// The marker this channel's last write ended its reply with; `''` before one.
    pub until_sentinel: String,
    /// Whether a `cancel(keep_alive)` asked for this channel to outlive the stop.
    ///
    /// # Invariant
    ///
    /// A state, not an argument: it survives the stop that set it, so a later stop
    /// that did not ask spares it too. `stop_every` reads this; nothing else writes
    /// it but `mark_detached` and `clear_detached`.
    pub detached: bool,
    /// The relay's pid, not [`Self::pid`]; `None` is a row written before the column, or a
    /// channel on a peer.
    pub relay_pid: Option<i64>,
    /// When that relay started, so a recycled pid is refused before a job is armed.
    pub relay_started_at: Option<i64>,
    /// Why a start on a peer failed, in the network's words.
    ///
    /// # Invariant
    ///
    /// Not an exit status, and never folded into one: a program that never started has
    /// no status to give, and a caller told an exit code would read it as the program's
    /// own failure. Set by the start that failed, cleared by the read that ends the row.
    pub start_error: Option<String>,
}

fn channel_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelRow> {
    Ok(ChannelRow {
        id: row.get(0)?,
        session: row.get(1)?,
        path: row.get(2)?,
        program: row.get(3)?,
        remote: row.get(4)?,
        dir: row.get(5)?,
        pid: row.get(6)?,
        started_at: row.get(7)?,
        upto: row.get::<_, i64>(8)?.max(0) as u64,
        wrote_at: row.get(9)?,
        wait_marker: row.get(10)?,
        until_sentinel: row.get(11)?,
        detached: row.get::<_, i64>(12)? != 0,
        relay_pid: row.get(13)?,
        relay_started_at: row.get(14)?,
        start_error: row.get(15)?,
    })
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: i64,
    pub name: String,
    pub status: SessionStatus,
    /// The model this session runs on, `provider/model_name`; the bare name when
    /// the roster could not place it.
    pub model: String,
    /// The context level a notice is sent at, as a share of the window, when the
    /// session was given one.
    pub context_limit: Option<u8>,
    /// Reasoning level in the roster's spelling, when the session was given
    /// one. `None` means the model's own default.
    pub thinking_effort: Option<String>,
    pub cwd: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// When its last turn ended; `None` is a session that never finished one.
    ///
    /// # Invariant
    ///
    /// Written by `finish_turn` and by nothing else, because the list is ordered
    /// by it: a tuning change has no turn to end.
    pub ended_at: Option<i64>,
    pub messages: u64,
    /// SPEC's `context (tok)`, `tps (latest)` and `ttft (latest)`: what the last
    /// completed request measured.
    pub usage: protocol::Usage,
    /// The endpoint this session's shells run on, when it is not `local`.
    pub remote: Option<String>,
    /// The tier every request sends, in the roster's spelling. `None` picks the
    /// shortest declared tier.
    pub cache_tier: Option<String>,
    /// Whether a periodic time notice keeps this session's prefix warm.
    pub cache_keepalive: bool,
    /// What this session is for: a read, or the work it may change.
    pub mode: crate::explore::Mode,
    /// The session's own live compact switch; `None` follows the home's `[agent]`.
    pub live_compact_enabled: Option<bool>,
    /// Its own interval; `None` follows the home's `[agent]`.
    pub live_compact_interval_tokens: Option<u64>,
    /// Its checkpoint projection; `None` follows the home's `[agent]`.
    pub live_compact_mode: Option<crate::live_compact::CompactMode>,
    /// Whether its head carries the one-shot meta plan; `None` follows `[agent]`.
    pub prefix_cache_plan: Option<bool>,
    /// The branch, and so the worktree, this session was born in; `None` made none.
    pub worktree: Option<String>,
    /// Whether that worktree's commits are all in the main line; `None` is unread.
    pub worktree_merged: Option<bool>,
    /// Whether it holds anything the main line does not; `None` is unread.
    pub worktree_changed: Option<bool>,
    /// The session this row is a disposable dream of; `None` is an ordinary one.
    pub dream_of: Option<i64>,
    /// The checkpoint generation this row's dreaming concerns; `None` never dreamed.
    pub dreamed_checkpoint_id: Option<i64>,
    /// The session this row is an archive of; `None` is an ordinary one.
    pub mentor_of: Option<i64>,
    /// SPEC's Goal, when this row holds one: `None` is a session with no standing
    /// instruction.
    ///
    /// # Invariant
    ///
    /// Read by the subquery in `SESSION_SELECT`, so the list a client is sent and the
    /// row a command reads answer one goal the same way.
    pub goal: Option<crate::goal::State>,
}

/// A dream clone: keep_alive off, live compact explicitly off, mode `work`.
/// See `docs/notes/server-dream.md`.
#[derive(Debug, Clone, Copy)]
pub struct Dream {
    pub source: i64,
    pub generation: i64,
}

/// What a clone wrote: the new session, its rows, and where it ends.
#[derive(Debug, Clone, Copy)]
pub struct CloneReport {
    pub id: i64,
    pub rows: usize,
    pub last_seq: i64,
}

/// One session that stopped with an error, as `Store::failures` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub id: i64,
    pub name: String,
    /// The model the failed turn ran on, `provider/model_name`.
    pub model: String,
    /// The last row a monitor turn was given.
    pub monitor_seq: i64,
    /// The session's newest row: this is what a monitor turn has not seen yet.
    pub last_seq: i64,
}

/// One row of the event log, as stored: `payload` JSON, parsed by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub id: i64,
    pub seq: i64,
    pub session_id: Option<i64>,
    pub kind: String,
    pub payload: String,
    pub created_at: i64,
}

/// # Invariant
///
/// `status` and `last_seq` come from the same snapshot: a reader is not told
/// about a session that moved on between the rows and the status. It is read in the same statement as `last_seq`, so it is the session's
/// state at the moment the window was taken, not a later guess.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub last_seq: i64,
    pub status: SessionStatus,
    pub messages: Vec<MessageRow>,
}

/// One row of the transcript, flattened for readers that are not the model.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MessageRow {
    pub seq: i64,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub text: String,
    /// The request this row answered, within its turn: 0 for a row no step wrote.
    pub step: Option<u64>,
    /// A `tool_result`'s verdict, as the turn it belongs to recorded it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// How long that tool ran, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// When a `tool_call` started, in milliseconds since the epoch.
    ///
    /// # Invariant
    ///
    /// Absent on a row written before the start was kept: a reader then counts from
    /// the moment it learned of the call, which is all such a row can say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// The provider's item this row was, when the row kept it: what names its block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// What one row of the transcript is, as a closed set.
///
/// # Invariant
///
/// Matched exhaustively wherever a row is decided about -- what a request sends,/// what a reader draws -- so a new kind is a build error at each. It was a `&str`,/// and the kind that reached a wildcard stored a message the model never got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Reasoning,
    ToolCall,
    ToolResult,
    Notice,
    ThinkingMark,
    Inject,
    Error,
    System,
    Tools,
    // The five head rows, one per slot. `System` and `Tools` are kept for 5-to-6 rows; a
    // version 7 session writes these.
    Instructions,
    AgentsMd,
    // Stored as `index`: a kind string is a row's disk identity, kept across the
    // plan rename.
    PlanRow,
    Info,
    BuiltinCall,
    LiveCompactRequest,
}

impl Kind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Reasoning => "reasoning",
            Kind::ToolCall => "tool_call",
            Kind::ToolResult => "tool_result",
            Kind::Notice => "notice",
            Kind::ThinkingMark => "thinking_mark",
            Kind::Inject => "inject",
            Kind::Error => "error",
            Kind::System => "system",
            Kind::Tools => "tools",
            Kind::Instructions => "instructions",
            Kind::AgentsMd => "agents_md",
            Kind::PlanRow => "index",
            Kind::Info => "info",
            Kind::BuiltinCall => "builtin_call",
            Kind::LiveCompactRequest => crate::live_compact::REQUEST_KIND,
        }
    }

    /// The variant a stored kind names; `None` is a row this build cannot name.
    pub(crate) fn parse(kind: &str) -> Option<Self> {
        match kind {
            "text" => Some(Kind::Text),
            "reasoning" => Some(Kind::Reasoning),
            "tool_call" => Some(Kind::ToolCall),
            "tool_result" => Some(Kind::ToolResult),
            "notice" => Some(Kind::Notice),
            "thinking_mark" => Some(Kind::ThinkingMark),
            "inject" => Some(Kind::Inject),
            "error" => Some(Kind::Error),
            "system" => Some(Kind::System),
            "tools" => Some(Kind::Tools),
            "instructions" => Some(Kind::Instructions),
            "agents_md" => Some(Kind::AgentsMd),
            "index" => Some(Kind::PlanRow),
            "info" => Some(Kind::Info),
            "builtin_call" => Some(Kind::BuiltinCall),
            other if other == crate::live_compact::REQUEST_KIND => Some(Kind::LiveCompactRequest),
            _ => None,
        }
    }
}

impl MessageRow {
    /// Flatten one stored row, for callers with no store at hand.
    pub(crate) fn parse(seq: i64, kind: &str, content: &str) -> Self {
        let value: serde_json::Value =
            serde_json::from_str(content).unwrap_or(serde_json::Value::Null);
        let str_of = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
        let mut row = MessageRow {
            seq,
            kind: kind.to_string(),
            role: None,
            call_id: None,
            name: None,
            text: String::new(),
            step: value.get("step").and_then(|v| v.as_u64()),
            ok: None,
            elapsed_ms: None,
            started_at: None,
            item_id: str_of("item_id"),
        };
        match Kind::parse(kind) {
            Some(Kind::Text) => {
                row.role = str_of("role");
                row.text = str_of("text").unwrap_or_default();
            }
            Some(Kind::Reasoning) => row.text = str_of("summary").unwrap_or_default(),
            Some(Kind::ToolCall) => {
                row.call_id = str_of("call_id");
                row.name = str_of("name");
                row.text = str_of("arguments").unwrap_or_default();
                row.started_at = value.get("started_at").and_then(serde_json::Value::as_i64);
            }
            Some(Kind::ToolResult) => {
                row.call_id = str_of("call_id");
                row.text = str_of("output").unwrap_or_default();
                // Absent on a row written before the outcome was kept: a read
                // of an old transcript then says nothing, not a guess.
                row.ok = value.get("ok").and_then(|v| v.as_bool());
                row.elapsed_ms = value.get("elapsed_ms").and_then(|v| v.as_u64());
            }
            // The harness talking: a notice to the reader alone, an error to both.
            Some(Kind::Notice | Kind::ThinkingMark | Kind::Inject | Kind::Error) => {
                row.text = str_of("text").unwrap_or_default()
            }
            // Version 5-to-6 kept the whole prompt in one row: render it as the five
            // labelled lines an old session now reads.
            Some(Kind::System) => {
                let mut out = String::new();
                // instructions
                out.push_str(&format!(
                    "instructions: {}\n",
                    str_of("instructions").unwrap_or_default()
                ));
                // agents.md -- the standing rules, kept on their own line.
                out.push_str(&format!(
                    "agents.md: {}\n",
                    str_of("agents_md").unwrap_or_default()
                ));
                // plan -- which references, never their bodies.
                out.push_str(&plan_text(&value));
                out.push('\n');
                // info -- the rest of the stamp, on one line.
                let cwd = str_of("cwd").unwrap_or_default();
                let model = str_of("model").unwrap_or_default();
                let remote = str_of("remote").unwrap_or_default();
                let tail = str_of("tail").unwrap_or_default();
                let parameters = str_of("parameters").unwrap_or_default();
                out.push_str(&format!(
                    "info: cwd={cwd}, model={model}, remote={remote}, tail={tail}, parameters={parameters}"
                ));
                row.text = out;
            }
            // The head in force, one row per line: real stored rows, so every reader sees
            // the same head.
            Some(Kind::Instructions) => {
                row.text = format!(
                    "instructions: {}",
                    str_of("instructions").unwrap_or_default()
                );
            }
            Some(Kind::AgentsMd) => {
                row.text = format!("agents.md: {}", str_of("agents_md").unwrap_or_default());
            }
            Some(Kind::PlanRow) => row.text = plan_text(&value),
            Some(Kind::Info) => {
                let cwd = str_of("cwd").unwrap_or_default();
                let model = str_of("model").unwrap_or_default();
                let remote = str_of("remote").unwrap_or_default();
                let tail = str_of("tail").unwrap_or_default();
                row.text = format!("info: cwd={cwd}, model={model}, remote={remote}, tail={tail}");
                // A head stamped before the section moved to the tool row keeps it here.
                if let Some(parameters) = str_of("parameters") {
                    row.text.push_str(&format!(", parameters={parameters}"));
                }
            }
            // The set in force: the names on the fold, the schema below it.
            Some(Kind::Tools) => row.text = tools_text(&value),
            Some(Kind::LiveCompactRequest) => row.text = "live compact requested".to_string(),
            // Something that ran at the provider, not here: it has no output to
            // show, so the line describes what it did instead.
            Some(Kind::BuiltinCall) => {
                let item = value.get("item").unwrap_or(&serde_json::Value::Null);
                row.text = activity_brief(item);
            }
            None => tracing::warn!("unknown message kind {kind}"),
        }
        row
    }
}

/// The plan line: which references the head carries, never their bodies.
///
/// # Invariant
///
/// A reader wants the citations and why each is there, so `plan` -- the expanded bodies
/// the provider already caches -- is never rendered. `plan_explicit` names what the
/// prompt requires outright, `plan_cached` what rode in as an ancestor; a row older than
/// both states `rooted`. Rows stamped before the rename carry `index_*` as the same
/// lists.
fn plan_text(value: &serde_json::Value) -> String {
    let list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let (mut required, mut riders) = (list("plan_explicit"), list("plan_cached"));
    if required.is_empty() && riders.is_empty() {
        (required, riders) = (list("index_explicit"), list("index_cached"));
    }
    if required.is_empty() && riders.is_empty() {
        (required, riders) = (list("rooted"), Vec::new());
    }
    let total = required.len() + riders.len();
    let mut text = format!("plan: {total} reference(s)");
    if !required.is_empty() || !riders.is_empty() {
        text.push_str(&format!(
            "\n  required: {}",
            match required.is_empty() {
                true => "(none)".to_string(),
                false => required.join(", "),
            }
        ));
    }
    if !riders.is_empty() {
        text.push_str(&format!("\n  cached: {}", riders.join(", ")));
    }
    text
}

/// The tool row: the names, the schema below them, and the section on the
/// arguments every call shares.
///
/// # Invariant
///
/// The schema is a request's bytes rather than a summary of them, so it is rendered
/// as stored -- the block folds to the names line until a reader opens it. The section
/// is part of this row rather than a row of its own: what it says is about calls.
fn tools_text(value: &serde_json::Value) -> String {
    let tools = value.get("tools").and_then(|v| v.as_array());
    let names = tools
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    item.get("name")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.get("type").and_then(|v| v.as_str()))
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let count = tools.map(|list| list.len()).unwrap_or(0);
    let head = format!("tools: {count} tool(s) [{names}]");
    let schema = match tools.map(|list| serde_json::to_string_pretty(list)) {
        Some(Ok(schema)) if !schema.is_empty() && count > 0 => format!("{head}\n{schema}"),
        _ => head,
    };
    match value
        .get("parameters")
        .and_then(|text| text.as_str())
        .filter(|text| !text.is_empty())
    {
        Some(parameters) => format!("{schema}\nparameters:\n{parameters}"),
        None => schema,
    }
}

/// The pictures a stored `tool_result` row recorded, by path.
pub(crate) fn images_of(value: &serde_json::Value) -> Vec<ImageRef> {
    value
        .get("images")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(ImageRef::from_json).collect())
        .unwrap_or_default()
}

/// The row a draft becomes when its item never finished.
///
/// # Invariant
///
/// Only what a request can send is stored: an answer, or the thought item itself. A
/// call's text is its arguments, which the call row carries, and an activity is
/// progress, never an answer -- both are `None`.
fn draft_row(
    part: &str,
    item_id: &str,
    turn: u64,
    text: &str,
    summary: &str,
) -> Option<(Kind, serde_json::Value)> {
    match part {
        "output" => Some((
            Kind::Text,
            json!({"role": "assistant", "text": text, "interrupted": true,
                   "item_id": item_id, "turn": turn}),
        )),
        // The item itself: a row a kill interrupted is one a request can send.
        "reasoning" => reasoning_item(item_id, text, summary).map(|item| {
            let shown = if text.trim().is_empty() {
                summary
            } else {
                text
            };
            (
                Kind::Reasoning,
                json!({"item": item, "summary": shown, "interrupted": true,
                       "item_id": item_id, "turn": turn}),
            )
        }),
        _ => None,
    }
}

/// The item a row is sent as: one standard Responses input item, decided once, here.
///
/// # Invariant
///
/// A request sends what is stored rather than re-deriving it, so the shape a provider
/// takes is computed on the way in. `None` is the row's own answer to "is any request
/// built from you": a notice, the prompt in force, a reasoning entry with no encrypted
/// blob, a provider item whose payload was stripped.
/// The item an interrupted thought is sent back as.
///
/// # Invariant
///
/// Both arrays are always there: `content` holds the thought with `reasoning_text`,
/// `summary` the provider's own summary with `summary_text`, and a stream that said
/// nothing contributes `[]`. An endpoint refuses an input item that omits the one it
/// reads. The text still goes where its deltas came from, never guessed.
/// See `docs/notes/server-store.md`.
pub(crate) fn reasoning_item(
    item_id: &str,
    text: &str,
    summary: &str,
) -> Option<serde_json::Value> {
    if text.trim().is_empty() && summary.trim().is_empty() {
        return None;
    }
    let parts = |part: &str, text: &str| {
        if text.trim().is_empty() {
            Vec::new()
        } else {
            vec![json!({"type": part, "text": text})]
        }
    };
    let mut item = json!({
        "type": "reasoning",
        "content": parts("reasoning_text", text),
        "summary": parts("summary_text", summary),
    });
    if !item_id.is_empty() {
        item["id"] = json!(item_id);
    }
    Some(item)
}

/// The stored row of a user message: its text, and the pictures it named.
fn user_row(expanded: &crate::meta::Expanded) -> serde_json::Value {
    let mut row = json!({"role": "user", "text": expanded.text});
    if !expanded.images.is_empty() {
        row["images"] = json!(
            expanded
                .images
                .iter()
                .map(|i| i.to_json())
                .collect::<Vec<_>>()
        );
    }
    row
}

/// A stored row a request can carry: `wire_item` gave it a wire form.
///
/// # Invariant
///
/// `seq` counts published events, and the harness's own bookkeeping is one of them
/// (`notice`, `live_compact_request`, a builtin call it cannot replay): `wire_item`
/// answers `None` for those, so their `content` is `NULL` and no request carries them.
/// The walk and a mask request's tape end must agree on this set, so both read it here.
/// See `docs/notes/server-llm.md`.
pub(crate) const SENDABLE_ROW: &str = "content IS NOT NULL";

/// A result exists only where its call does; a cut takes both.
/// See `docs/notes/server-handover.md`.
fn check_tool_result(
    conn: &rusqlite::Connection,
    session_id: i64,
    kind: Kind,
    content: &serde_json::Value,
) -> anyhow::Result<()> {
    if matches!(kind, Kind::ToolResult)
        && let Some(call_id) = content.get("call_id").and_then(|value| value.as_str())
    {
        let held: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages
                             WHERE session_id = ?1 AND kind = 'tool_call' AND call_id = ?2)",
            params![session_id, call_id],
            |row| row.get(0),
        )?;
        if !held {
            anyhow::bail!("call {call_id} is not in this transcript, so its answer is not a row");
        }
    }
    Ok(())
}

fn wire_item(kind: Kind, value: &serde_json::Value) -> Option<serde_json::Value> {
    let text_of = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // Pictures stay in `display` and resolve per request.
    match kind {
        // Records a request reads, not messages it sends: `prompt`/`tool_set` rebuild the
        // wire head.
        Kind::System
        | Kind::Tools
        | Kind::Instructions
        | Kind::AgentsMd
        | Kind::PlanRow
        | Kind::Info => None,
        // An injection is a user turn to the model: the kind names the reader's block.
        Kind::Text | Kind::Inject => {
            let role = text_of("role");
            Some(if role == "assistant" {
                json!({"role": "assistant", "content": [{"type": "output_text", "text": text_of("text")}]})
            } else {
                json!({"role": role, "content": text_of("text")})
            })
        }
        // Sent as well as shown: the session that failed reads why. `server-agent.md`.
        Kind::Error => Some(json!({
            "role": "user",
            "content": crate::prompts::harness_wrap(text_of("text")),
        })),
        Kind::Reasoning => {
            // Byte for byte, never rebuilt; see `docs/notes/server-store.md`.
            if let Some(item) = value.get("item").filter(|item| item.is_object()) {
                return Some(item.clone());
            }
            let mut item = json!({"type": "reasoning", "content": [], "summary": []});
            match value.get("encrypted").and_then(|v| v.as_str()) {
                Some(encrypted) => item["encrypted_content"] = json!(encrypted),
                // No blob -- an interrupted thought. The text is all there is, so it
                // is replayed as what it says rather than dropped.
                None => {
                    let text = value.get("summary").and_then(|v| v.as_str())?;
                    if text.trim().is_empty() {
                        return None;
                    }
                    item["summary"] = json!([{"type": "summary_text", "text": text}]);
                }
            }
            if let Some(id) = value.get("item_id").and_then(|v| v.as_str()) {
                item["id"] = json!(id);
            }
            Some(item)
        }
        Kind::ToolCall => Some(json!({
            "type": "function_call",
            "call_id": text_of("call_id"),
            "name": text_of("name"),
            "arguments": text_of("arguments"),
        })),
        // A boundary the harness draws, not a thing the reader said: see
        // `docs/notes/server-store.md`.
        Kind::ThinkingMark => Some(json!({"role": "user", "content": text_of("text")})),
        Kind::ToolResult => Some(json!({
            "type": "function_call_output",
            "call_id": text_of("call_id"),
            "output": text_of("output"),
        })),
        Kind::BuiltinCall => {
            let item = value.get("item")?;
            if item.is_null() {
                return None;
            }
            let replayable = value
                .get("replayable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            // Read back now, not at send time: replayability is the row's property.
            crate::llm::sendable_activity(item, replayable, crate::blobs::dir())
        }
        // Records a request reads rather than messages it sends: the harness.
        Kind::Notice | Kind::LiveCompactRequest => None,
    }
}

/// The operator-facing name of a provider tool: `web_search_call` -> `web_search`.
pub(crate) fn activity_name(item_type: &str) -> &str {
    item_type.trim_end_matches("_call")
}

/// What an activity item says about itself: the operation, the query, the URL.
///
/// # Invariant
///
/// A leading space when there is something to say, nothing at all when there is
/// not: both readers append it, so an absent detail must not become `" "`.
/// Fields are looked up, never assumed: DeepSeek sends `action.queries` and
/// `action.type`, where other examples send `action.query`.
pub(crate) fn activity_detail(item: &serde_json::Value) -> String {
    let action = &item["action"];
    let name = activity_name(item["type"].as_str().unwrap_or("call"));
    let mut out = String::new();
    // DeepSeek reports an `open_page` under a `web_search_call`, so say the
    // operation when the name does not.
    if let Some(operation) = action["type"].as_str() {
        if !name.ends_with(operation) {
            out.push_str(&format!(" {operation}"));
        }
    }
    if let Some(query) = action["query"].as_str() {
        out.push_str(&format!(" {query:?}"));
    } else if let Some(queries) = action["queries"].as_array() {
        // A search may carry several terms; the rest stay out of a one-line row.
        if let Some(first) = queries.iter().filter_map(|q| q.as_str()).next() {
            out.push_str(&format!(" {first:?}"));
            let extra = queries.len().saturating_sub(1);
            if extra > 0 {
                out.push_str(&format!(" (+{extra} more)"));
            }
        }
    } else if let Some(url) = action["url"].as_str() {
        // A provider may tag the URL with its own call id; it is not part of it.
        let url = url.split("#ws_call_id=").next().unwrap_or(url);
        out.push_str(&format!(" {url}"));
    } else if let Some(text) = item["revised_prompt"].as_str() {
        out.push_str(&format!(" {text:?}"));
    }
    match item["status"].as_str() {
        None | Some("completed") | Some("in_progress") => {}
        Some(status) => out.push_str(&format!(" ({status})")),
    }
    out
}

/// One readable line for a provider tool item: `web_search "rust async book"`.
///
/// # Invariant
///
/// An absent field is left out, never rendered as `{}` and never guessed at:
/// this line is what `get_messages` shows, and a blank one reads as "nothing
/// happened here". See `docs/notes/server-store.md`.
pub(crate) fn activity_brief(item: &serde_json::Value) -> String {
    let Some(kind) = item["type"].as_str() else {
        return "a provider tool ran (its item was not recorded)".to_string();
    };
    format!("{}{}", activity_name(kind), activity_detail(item))
}

// One shape for every reader: the scan, the store and the request all agree.
pub use crate::image::ImageRef;

pub fn status_name(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Running => "running",
        SessionStatus::Error => "error",
    }
}

fn parse_status(s: &str) -> SessionStatus {
    match s {
        "running" => SessionStatus::Running,
        "error" => SessionStatus::Error,
        _ => SessionStatus::Idle,
    }
}

/// The model's own name: what follows the provider in `provider/model_name`.
fn bare_model(model: &str) -> &str {
    model.split_once('/').map(|(_, name)| name).unwrap_or(model)
}

/// What a failed insert means.
///
/// # Invariant
///
/// Only a `UNIQUE` violation is "already exists". Every other constraint is a bug
/// in this module, and saying "already exists" for one would send a reader looking
/// for a session that is not there.
fn duplicate_session(name: &str, e: rusqlite::Error) -> anyhow::Error {
    let text = e.to_string();
    let unique = matches!(e, rusqlite::Error::SqliteFailure(ref f, _)
        if f.code == rusqlite::ErrorCode::ConstraintViolation)
        && text.contains("UNIQUE");
    if unique {
        return anyhow::anyhow!("session {name:?} already exists");
    }
    anyhow::Error::from(e)
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
