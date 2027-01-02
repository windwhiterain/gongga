//! Everything durable lives in SQLite.
//! See `docs/notes/server-store.md`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::Context;
use protocol::SessionStatus;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Provider-only tool result text; `wire_item` consumes it, never `display`.
pub(crate) const WIRE_OUTPUT: &str = "wire_output";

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
    /// The start card: name, the first turn's time and cwd. Stamped once.
    #[serde(default)]
    pub tail: Option<String>,
    /// Legacy field, never sent. Current heads keep shared arguments in the tool row.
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
    /// Which stored change wrote this row: `first`, read by a person only.
    #[serde(default)]
    pub event: String,
}

/// What the model is told about a call that never returned: the
/// `interrupted_call` template.
pub fn interrupted_call() -> String {
    crate::prompts::shared()
        .text("interrupted_call")
        .unwrap_or_default()
}

/// The payload value that states the harness wrote a row.
pub const BY_HARNESS: &str = "harness";

/// The payload value that states a person wrote a row.
pub const BY_OPERATOR: &str = "operator";

/// Whether the harness, rather than a person, said this row's words.
///
/// # Invariant
///
/// Authorship is read here alone. New rows state `by`; a row that states nothing is
/// read by its kind, because kind was the only authorship older rows carried.
pub(crate) fn said_by_harness(kind: Kind, value: &serde_json::Value) -> bool {
    if let Some(by) = value.get("by").and_then(serde_json::Value::as_str) {
        return by == BY_HARNESS;
    }
    matches!(
        kind,
        Kind::Inject | Kind::Error | Kind::ThinkingMark | Kind::Notice | Kind::LiveCompactRequest
    )
}

/// Adds the provider-visible harness marker exactly once.
///
/// # Invariant
///
/// Canonical text stays unwrapped; projection adds the marker for harness rows. A
/// text that already carries the marker is left alone rather than wrapped twice.
fn harness_text(text: String, harness: bool) -> String {
    let wrapped = text.starts_with("<harness>") && text.ends_with("</harness>");
    if harness && !wrapped {
        crate::prompts::harness_wrap(text)
    } else {
        text
    }
}

/// One stored text as the provider reads it.
fn sent_text(kind: Kind, value: &serde_json::Value) -> String {
    let text = value
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    harness_text(text, said_by_harness(kind, value))
}

/// Every table before `channels`: the schema is assembled around that one, which a
/// migration needs on its own.

/// The channels table alone, so a migration can rebuild it from one statement.

/// Every table after `channels`.

/// The guards a new database carries from its first open.

/// The whole schema, with `channels` in its established place. Every table and the triggers that keep stored rows honest.
/// # Invariant
///
/// One file each, so a client can open a database with the very same tables: its
/// state is a copy of this one, and a schema of its own would make that a second
/// model. See `docs/notes/client-store.md`.
const TABLES: &str = include_str!("schema_tables.sql");
const TRIGGERS: &str = include_str!("schema_triggers.sql");

fn schema() -> &'static str {
    static WHOLE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    WHOLE.get_or_init(|| {
        format!(
            "{TABLES}
{TRIGGERS}"
        )
    })
}

/// What a character costs when nothing has been measured; see `docs/notes/server-store.md`.
pub const CHARS_PER_TOKEN: f64 = 4.0;

/// The tables one session's rows live in, and the column that names the session.
///
/// # Invariant
///
/// The one list the archive copies and the delete below mirrors: a table that
/// names a session is a row here, or archiving would leave half a session behind.
/// See `docs/notes/server-archive.md`.
const ARCHIVED_TABLES: &[(&str, &str)] = &[
    ("sessions", "id"),
    ("messages", "session_id"),
    ("steps", "session_id"),
    ("tool_calls", "session_id"),
    ("events", "session_id"),
    ("drafts", "session_id"),
    ("goals", "session_id"),
    ("outline_marks", "session_id"),
    ("pending_tasks", "session"),
    ("detached_jobs", "session"),
    ("schedules", "session"),
    ("subscriptions", "session"),
    ("channels", "session"),
    ("state", "session"),
];

/// The head occupies indexes `1..=HEAD_SLOTS`: instructions, tools, agents_md, index, and info. Ordinary rows follow.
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

/// The row that answers a call nothing answered, in the step the call is in.
fn interrupted_result(call_id: &str, call: &serde_json::Value) -> serde_json::Value {
    let mut payload = json!({
        "call_id": call_id,
        "output": interrupted_call(),
        "attachments": [],
        "step": call.get("step").cloned().unwrap_or_default(),
        "ok": false,
        "elapsed_ms": 0,
        "tool": call.get("name").and_then(|v| v.as_str()).unwrap_or_default(),
        "by": BY_HARNESS,
    });
    // The answer belongs to the step the call is in, not to one of its own.
    if let Some(turn) = call.get("turn") {
        payload["turn"] = turn.clone();
    }
    payload
}

impl Store {
    /// Opens the database, creating the current schema only when it has no tables.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if path != Path::new(":memory:") {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
                // Beside the database, because that is the one place that knows
                // where it is. See `docs/notes/server-multimodal.md`.
                crate::multimodal::pictures::install(&parent.join("pictures"));
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let has_tables: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table')",
            [],
            |row| row.get(0),
        )?;
        if !has_tables {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(schema())?;
            crate::live_compact::create_schema(&tx)?;
            crate::memory::create_schema(&tx)?;
            tx.commit()?;
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    /// The connection every attachment and upload row is read and written through.
    ///
    /// # Invariant
    ///
    /// One handle, because `multimodal::uploads` writes the table `pictures` rows are keyed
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
            "INSERT INTO sessions (session_key, name, status, model, model_name, cwd, created_at,
                                   updated_at, remote, worktree, worktree_merged, worktree_changed,
                                   cache_keepalive)
             VALUES ('gongga-' || lower(hex(randomblob(16))), ?1, 'idle', ?2, ?3, ?4, ?5, ?5,
                     ?6, ?7, ?8, ?9, 0)",
            params![
                name,
                model,
                crate::providers::bare_model(model),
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
    /// The two sessions read the same: same rows at the same `index`, same model,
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
        // Every column is copied unless REPLACED names it; a later column rides along.
        // See `docs/notes/server-store.md`.
        const REPLACED: &[(&str, &str)] = &[
            // The copy's own identity and times.
            ("id", "NULL"),
            ("name", "?2"),
            ("status", "'idle'"),
            ("created_at", "?3"),
            ("updated_at", "?3"),
            // The source's run ended where it ended; the copy has not run.
            ("canceled", "0"),
            ("waiting_until", "NULL"),
            ("ended_at", "NULL"),
            ("live_compact", "CASE WHEN ?4 IS NULL THEN NULL ELSE 0 END"),
            ("live_compact_origin_index", "NULL"),
            ("live_compact_baseline_tokens", "NULL"),
            ("live_compact_interval_tokens", "NULL"),
            ("live_compact_interval_effective", "NULL"),
            // A plain copy keeps the source's choices; a dream starts from the home's.
            (
                "cache_keepalive",
                "CASE WHEN ?4 IS NULL THEN cache_keepalive ELSE 0 END",
            ),
            ("mode", "CASE WHEN ?4 IS NULL THEN mode ELSE 'all' END"),
            // Placement and lineage belong to the source: a branch has one session.
            ("target", "NULL"),
            ("worktree", "NULL"),
            ("worktree_merged", "NULL"),
            ("worktree_changed", "NULL"),
            ("mentor_of", "NULL"),
            ("answer_headers_ms", "NULL"),
            ("keepalive_handoff_at", "NULL"),
            // The dream is this copy's, when it is one.
            ("dream_of", "?4"),
            ("dreamed_checkpoint_id", "?5"),
        ];
        let columns = Self::columns_of(&tx, "sessions")?;
        let mut names = Vec::with_capacity(columns.len());
        let mut values = Vec::with_capacity(columns.len());
        for column in columns {
            let quoted = format!("\"{column}\"");
            let value = REPLACED
                .iter()
                .find(|(name, _)| *name == column.as_str())
                .map_or_else(|| quoted.clone(), |(_, value)| (*value).to_string());
            names.push(quoted);
            values.push(value);
        }
        let copied = tx
            .execute(
                &format!(
                    "INSERT INTO sessions ({}) SELECT {} FROM sessions WHERE name = ?1",
                    names.join(", "),
                    values.join(", ")
                ),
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
                   ORDER BY [index]"
            ),
            params![source, id],
        )?;
        let last_index = tx.query_row(
            "SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(CloneReport {
            id,
            rows,
            last_index,
        })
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
        for table in ["pending_tasks", "detached_jobs", "schedules", "state"] {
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
                    (SELECT g.state FROM goals g WHERE g.session_id = s.id) AS goal,
                    s.extensions, s.skills, s.harness_control,
                    s.active_at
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
    /// The origin is the gate, read from the failed turn's row: a session that
    /// broke elsewhere stays in `error` and is nobody's report. A row predating
    /// the origin counts as "not the provider's".
    pub fn failures(&self) -> anyhow::Result<Vec<Failure>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, COALESCE(s.model, s.model_name),
                    s.monitor_index,
                    COALESCE((SELECT MAX(m.[index]) FROM messages m WHERE m.session_id = s.id), 0)
             FROM sessions s WHERE s.status = 'error'
               AND COALESCE((SELECT json_extract(e.payload, '$.origin') FROM events e
                             WHERE e.session_id = s.id AND e.kind = 'turn_failed'
                             ORDER BY e.id DESC LIMIT 1), '') = 'provider'
             ORDER BY s.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Failure {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    model: r.get(2)?,
                    monitor_index: r.get(3)?,
                    last_index: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every session still retrying a provider request.
    ///
    /// # Invariant
    ///
    /// A retry is not a terminal failure: the session stays running. The event's
    /// `turn` and `step` name the request episode, so the monitor can report it once
    /// without treating the session as failed. See `docs/notes/server-monitor.md`.
    pub fn retrying(&self) -> anyhow::Result<Vec<Retry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, COALESCE(s.model, s.model_name),
                    s.monitor_index,
                    COALESCE((SELECT MAX(m.[index]) FROM messages m WHERE m.session_id = s.id), 0),
                    e.id,
                    COALESCE(json_extract(e.payload, '$.turn'), 0),
                    COALESCE(json_extract(e.payload, '$.step'), 0)
             FROM sessions s
             JOIN events e ON e.id = (
                    SELECT id FROM events
                     WHERE session_id = s.id AND kind = 'llm_attempt'
                     ORDER BY id DESC LIMIT 1
             )
             WHERE s.status IN ('running', 'wait')
               AND json_extract(e.payload, '$.outcome') = 'send_failed'
             ORDER BY s.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Retry {
                    failure: Failure {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        model: r.get(2)?,
                        monitor_index: r.get(3)?,
                        last_index: r.get(4)?,
                    },
                    event_id: r.get(5)?,
                    turn: r.get(6)?,
                    step: r.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One event row by id, when the log still holds it.
    pub fn event(&self, id: i64) -> anyhow::Result<Option<EventRow>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT id, [index], session_id, kind, payload, created_at \
                 FROM events WHERE id = ?1",
                params![id],
                |r| {
                    Ok(EventRow {
                        id: r.get(0)?,
                        index: r.get(1)?,
                        session_id: r.get(2)?,
                        kind: r.get(3)?,
                        payload: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records that a monitor turn has had this session's transcript, up to `index`.
    ///
    /// # Invariant
    ///
    /// Written after the turn is handed over, never before: a crash between the
    /// two repeats a report, which is recoverable, where the other order loses one.
    pub fn mark_monitored(&self, session_id: i64, index: i64) -> anyhow::Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE sessions SET monitor_index = ?2 WHERE id = ?1",
            params![session_id, index],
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
    pub fn last_message_index(&self, session_id: i64) -> anyhow::Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COALESCE((SELECT MAX([index]) FROM messages WHERE session_id = ?1), 0)",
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
            extensions: r.get(31)?,
            skills: r.get(32)?,
            harness_control: r.get::<_, i64>(33)? != 0,
            active_at: r.get(34)?,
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

    /// The session's harness-control permission, written apart from model tuning.
    pub fn set_session_harness_control(&self, id: i64, allowed: bool) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET harness_control = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(allowed), now_millis(), id],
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

    /// Records the fields skills declare for this session, as their JSON object, or
    /// `None` when it holds none.
    ///
    /// # Invariant
    ///
    /// One write for the whole object, so no reader sees a patch half applied: a delta
    /// names the keys it changes and the rest of the row is what it already held.
    pub fn set_session_extensions(&self, id: i64, extensions: Option<&str>) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET extensions = ?1, updated_at = ?2 WHERE id = ?3",
            params![extensions, now_millis(), id],
        )?;
        Ok(())
    }

    /// Records the skills this session imported, as their JSON array, or `None`
    /// when it holds none.
    ///
    /// # Invariant
    ///
    /// One write for the whole list, so no reader sees an import half applied: the
    /// command that changes one name states the whole list it leaves behind.
    pub fn set_session_skills(&self, id: i64, skills: Option<&str>) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET skills = ?1, updated_at = ?2 WHERE id = ?3",
            params![skills, now_millis(), id],
        )?;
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

    /// What this session's programs run as, in the mode's own spelling, as a named
    /// command set it.
    pub fn set_session_mode(&self, id: i64, mode: &str) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE sessions SET mode = ?1, updated_at = ?2 WHERE id = ?3",
            params![mode, now_millis(), id],
        )?;
        Ok(())
    }

    /// Marks or unmarks one path.
    ///
    /// # Invariant
    ///
    /// One row per marked path, and the path is the whole key: a mark holds every
    /// session under the path and outlives the sessions it holds, so a path that
    /// names none yet is a row like any other. See `docs/notes/server-archive.md`.
    pub fn set_path_mark(&self, path: &str, marked: bool) -> anyhow::Result<()> {
        match marked {
            true => self.lock().execute(
                "INSERT OR IGNORE INTO path_marks (path) VALUES (?1)",
                params![path],
            )?,
            false => self
                .lock()
                .execute("DELETE FROM path_marks WHERE path = ?1", params![path])?,
        };
        Ok(())
    }

    /// Every marked path, in name order.
    ///
    /// # Invariant
    ///
    /// The whole set, and the only source of a pin: a session is marked because a
    /// path that covers it is here (`protocol::marked_by`), never a column of its
    /// own row.
    pub fn path_marks(&self) -> anyhow::Result<std::collections::BTreeSet<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare_cached("SELECT path FROM path_marks ORDER BY path")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut marks = std::collections::BTreeSet::new();
        for row in rows {
            marks.insert(row?);
        }
        Ok(marks)
    }

    /// Writes the watch instant on every session a connection renders.
    ///
    /// # Invariant
    ///
    /// One statement for the whole set, so a watch that names three sessions is one
    /// write and a session the set never named keeps the instant it had.
    pub fn touch_sessions_active(&self, names: &[String], at: i64) -> anyhow::Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut touched = 0;
        for name in names {
            touched += tx.execute(
                "UPDATE sessions SET active_at = ?1 WHERE name = ?2",
                params![at, name],
            )?;
        }
        tx.commit()?;
        Ok(touched)
    }

    /// States one outline node's key mark for a session.
    ///
    /// # Invariant
    ///
    /// One row per marked transcript row: the row is append-only, so a mark names
    /// the same answer across restarts. A session's delete takes its marks with it
    /// through the foreign key.
    pub fn set_outline_mark(
        &self,
        session_id: i64,
        index: i64,
        marked: bool,
    ) -> anyhow::Result<()> {
        let conn = self.lock();
        match marked {
            true => conn.execute(
                "INSERT OR IGNORE INTO outline_marks (session_id, [index]) VALUES (?1, ?2)",
                params![session_id, index],
            )?,
            false => conn.execute(
                "DELETE FROM outline_marks WHERE session_id = ?1 AND [index] = ?2",
                params![session_id, index],
            )?,
        };
        Ok(())
    }

    /// The outline rows this session marks as key.
    pub fn outline_marks(
        &self,
        session_id: i64,
    ) -> anyhow::Result<std::collections::BTreeSet<i64>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare_cached("SELECT [index] FROM outline_marks WHERE session_id = ?1")?;
        let rows = stmt.query_map(params![session_id], |r| r.get::<_, i64>(0))?;
        let mut marks = std::collections::BTreeSet::new();
        for row in rows {
            marks.insert(row?);
        }
        Ok(marks)
    }

    /// Whether any work still belongs to one session: a turn owed, a goal, a dream or a job.
    ///
    /// # Invariant
    ///
    /// One statement over every table that can name the session, so the archive
    /// sweep asks once and a table it forgot would be a missing term here.
    pub fn session_held(&self, id: i64, name: &str) -> anyhow::Result<bool> {
        let conn = self.lock();
        let held: i64 = conn.query_row(
            "SELECT
                EXISTS(SELECT 1 FROM sessions WHERE id = ?1
                       AND (canceled != 0 OR waiting_until IS NOT NULL))
             OR EXISTS(SELECT 1 FROM goals WHERE session_id = ?1)
             OR EXISTS(SELECT 1 FROM drafts WHERE session_id = ?1)
             OR EXISTS(SELECT 1 FROM sessions WHERE dream_of = ?1)
             OR EXISTS(SELECT 1 FROM schedules WHERE session = ?2)
             OR EXISTS(SELECT 1 FROM subscriptions WHERE session = ?2)
             OR EXISTS(SELECT 1 FROM channels WHERE session = ?2)
             OR EXISTS(SELECT 1 FROM detached_jobs WHERE session = ?2)
             OR EXISTS(SELECT 1 FROM pending_tasks WHERE session = ?2)",
            params![id, name],
            |r| r.get(0),
        )?;
        Ok(held != 0)
    }

    /// The archive database beside the live one: `archive.db` in the same home.
    pub fn archive_path(&self) -> PathBuf {
        match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join("archive.db"),
            _ => PathBuf::from("archive.db"),
        }
    }

    /// Moves one session out of the live database and into `archive.db` beside it.
    ///
    /// # Invariant
    ///
    /// The archive database is one fixed table no migration touches:
    /// `archived_rows(session, table_name, row, archived_at)`, each row the JSON
    /// object of its columns. The copy commits before the live rows go, and rows
    /// already archived for the session are replaced, so a retry writes one archive.
    /// Answers the rows moved; `None` is a name no row holds.
    pub fn archive_session(&self, name: &str) -> anyhow::Result<Option<usize>> {
        let mut conn = self.lock();
        let Some(id): Option<i64> = conn
            .query_row(
                "SELECT id FROM sessions WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut rows: Vec<(&'static str, String)> = Vec::new();
        for (table, key) in ARCHIVED_TABLES {
            let value = match *key {
                "session" => rusqlite::types::Value::Text(name.to_string()),
                _ => rusqlite::types::Value::Integer(id),
            };
            let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE {key} = ?1"))?;
            let columns: Vec<String> = stmt
                .column_names()
                .iter()
                .map(|column| (*column).to_string())
                .collect();
            let mut query = stmt.query(params![value])?;
            while let Some(row) = query.next()? {
                let mut object = serde_json::Map::new();
                for (at, column) in columns.iter().enumerate() {
                    let value = match row.get_ref(at)? {
                        rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                        rusqlite::types::ValueRef::Integer(n) => serde_json::json!(n),
                        rusqlite::types::ValueRef::Real(f) => serde_json::json!(f),
                        rusqlite::types::ValueRef::Text(t) => {
                            serde_json::Value::String(String::from_utf8_lossy(t).into_owned())
                        }
                        rusqlite::types::ValueRef::Blob(b) => anyhow::bail!(
                            "a {table} row holds a blob ({column}, {} bytes), which the \
                             archive stores as columns only",
                            b.len()
                        ),
                    };
                    object.insert(column.clone(), value);
                }
                rows.push((*table, serde_json::Value::Object(object).to_string()));
            }
        }
        let moved = rows.len();
        let archived_at = now_millis();
        let archive = Connection::open(self.archive_path())?;
        archive.pragma_update(None, "journal_mode", "WAL")?;
        archive.execute_batch(
            "CREATE TABLE IF NOT EXISTS archived_rows (
                 id INTEGER PRIMARY KEY,
                 session TEXT NOT NULL,
                 table_name TEXT NOT NULL,
                 row TEXT NOT NULL,
                 archived_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS archived_rows_by_session
                 ON archived_rows(session, id);",
        )?;
        {
            let tx = archive.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM archived_rows WHERE session = ?1",
                params![name],
            )?;
            for (table, row) in &rows {
                tx.execute(
                    "INSERT INTO archived_rows (session, table_name, row, archived_at) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![name, table, row, archived_at],
                )?;
            }
            tx.commit()?;
        }
        // The live rows go only after the archive holds every one of them.
        let tx = conn.transaction()?;
        // The session row goes first: its delete cascades the transcript and the
        // cut trigger spares a session that is gone.
        tx.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        for (table, key) in ARCHIVED_TABLES {
            if *table == "sessions" {
                continue;
            }
            let value = match *key {
                "session" => rusqlite::types::Value::Text(name.to_string()),
                _ => rusqlite::types::Value::Integer(id),
            };
            tx.execute(
                &format!("DELETE FROM {table} WHERE {key} = ?1"),
                params![value],
            )?;
        }
        tx.commit()?;
        Ok(Some(moved))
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

    /// Appends a message and returns its index within the session.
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
        let index: i64 = conn.query_row(
            "INSERT INTO messages
                 (session_id, [index], kind, content, display, call_id, turn, step, created_at)
             VALUES (
                ?1,
                -- Slots 1 through 5 are reserved for the head; the first transcript row is 6.
                -- A draft that reserved a number keeps it, so this row goes after every
                -- reservation: no append may take a row a stream is already drawn as.
                (SELECT MAX(COALESCE((SELECT MAX([index]) FROM messages WHERE session_id = ?1), 5),
                            COALESCE((SELECT MAX([index]) FROM drafts  WHERE session_id = ?1), 5)) + 1),
                ?2,
                ?3,
                ?4,
                ?5,
                ?6,
                ?7,
                ?8
             )
             RETURNING [index]",
            params![
                session_id,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(&display_content(content))?,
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
        Ok(index)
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
        index: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<()> {
        Self::append_message_at_conn(&self.lock(), session_id, index, kind, content)
    }

    pub(crate) fn append_message_at_conn(
        conn: &rusqlite::Connection,
        session_id: i64,
        index: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<()> {
        check_tool_result(conn, session_id, kind, content)?;
        let taken: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE session_id = ?1 AND [index] = ?2)",
            params![session_id, index],
            |row| row.get(0),
        )?;
        if taken {
            anyhow::bail!("row {index} of this session is already written");
        }
        conn.execute(
            "INSERT INTO messages
                 (session_id, [index], kind, content, display, call_id, turn, step, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session_id,
                index,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(&display_content(content))?,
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

    /// Drops every row after `index`, returning how many went.
    ///
    /// # Invariant
    ///
    /// Only a failed request attempt's own rows: its window was pinned to `index`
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

    pub fn truncate_after(&self, session_id: i64, index: i64) -> anyhow::Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let discarded = {
            let mut statement = tx.prepare(
                "SELECT id FROM live_compact_checkpoints
                 WHERE session_id = ?1 AND result_index > ?2",
            )?;
            let rows =
                statement.query_map(params![session_id, index], |row| row.get::<_, i64>(0))?;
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
                    AND [index] = (SELECT MAX([index]) FROM messages WHERE session_id = ?1)
                    AND [index] > ?2",
                params![session_id, index],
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
    pub fn last_index(&self, session_id: i64) -> anyhow::Result<i64> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?)
    }

    /// Rows in an inclusive `index` window, oldest first. See `docs/notes/server-store.md`.
    pub fn messages_between(
        &self,
        session_id: i64,
        first: i64,
        last: i64,
    ) -> anyhow::Result<Transcript> {
        let conn = self.lock();
        // One statement: rows and status from the same snapshot. Both
        // sub-selects coalesce so a missing id reads empty and idle.
        let (last_index, status): (i64, SessionStatus) = conn.query_row(
            "SELECT COALESCE((SELECT MAX([index]) FROM messages WHERE session_id = ?1), 0),
                    COALESCE((SELECT status FROM sessions WHERE id = ?1), 'idle')",
            params![session_id],
            |r| Ok((r.get(0)?, parse_status(&r.get::<_, String>(1)?))),
        )?;
        let mut stmt = conn.prepare(
            "SELECT [index], kind, display, content FROM messages
             WHERE session_id = ?1 AND [index] >= ?2 AND [index] <= ?3
             ORDER BY [index] ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id, first, last], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let messages = rows
            .into_iter()
            .map(|(index, kind, display, wire)| {
                MessageRow::parse_stored(index, &kind, &display, wire.as_deref())
            })
            .collect();
        Ok(Transcript {
            last_index,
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
             ORDER BY [index] DESC LIMIT 8",
        )?;
        let rows = stmt.query_map(params![session_id], |r| r.get::<_, String>(0))?;
        for row in rows {
            if let Some(text) = assistant_text(&row?) {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    /// One turn's final answer: its last assistant text row, or `None`.
    ///
    /// # Invariant
    ///
    /// The outline's node identity is this row's `[index]`, append-only like every
    /// transcript row, so a mark or a jump names the same answer across restarts
    /// and checkpoints. The assistant check is the one [`Self::last_answer`] makes:
    /// a `text` row the model did not write is not an answer.
    pub fn answer_row_of_turn(
        &self,
        session_id: i64,
        turn: i64,
    ) -> anyhow::Result<Option<(i64, String)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT [index], display FROM messages WHERE session_id = ?1 AND turn = ?2 \
             AND kind = 'text' ORDER BY [index] DESC LIMIT 8",
        )?;
        let rows = stmt.query_map(params![session_id, turn], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (index, display) = row?;
            if let Some(text) = assistant_text(&display) {
                return Ok(Some((index, text)));
            }
        }
        Ok(None)
    }

    /// One session's outline nodes in turn order, as `(turn, index, label)`.
    ///
    /// # Invariant
    ///
    /// Read from the event log's own kind seek, never a walk of the transcript:
    /// the record was written once at the turn's end and carries the row. A record
    /// from before the outline states no `answer_index` and is no node -- nothing
    /// here invents a row for it. The label is the answer's first non-empty line:
    /// body-derived, so only a watcher receives it.
    pub fn outline_nodes(&self, session_id: i64) -> anyhow::Result<Vec<(i64, i64, String)>> {
        // Hold the store lock only for SQL, never for JSON parsing.
        let payloads: Vec<String> = {
            let conn = self.lock();
            let mut stmt = conn.prepare_cached(
                "SELECT payload FROM events WHERE session_id = ?1 AND kind = 'turn_end' \
                 ORDER BY id",
            )?;
            let rows = stmt.query_map(params![session_id], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut nodes = Vec::with_capacity(payloads.len());
        for row in payloads {
            let payload: serde_json::Value =
                serde_json::from_str(&row).unwrap_or(serde_json::Value::Null);
            let (Some(turn), Some(index)) = (
                payload.get("turn").and_then(serde_json::Value::as_i64),
                payload
                    .get("answer_index")
                    .and_then(serde_json::Value::as_i64),
            ) else {
                continue;
            };
            let label = payload
                .get("answer")
                .and_then(serde_json::Value::as_str)
                .and_then(|answer| answer.lines().map(str::trim).find(|line| !line.is_empty()))
                .unwrap_or_default()
                .to_string();
            nodes.push((turn, index, label));
        }
        Ok(nodes)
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
        let cell = |index: i64, kinds: &[&str]| -> anyhow::Result<Option<serde_json::Value>> {
            let placeholders = std::iter::repeat_n("?", kinds.len())
                .collect::<Vec<_>>()
                .join(", ");
            let mut statement = conn.prepare(&format!(
                "SELECT display FROM messages\n                 WHERE session_id = ?1 AND [index] = ?2 AND kind IN ({placeholders})\n                 ORDER BY id DESC LIMIT 1"
            ))?;
            let mut bound: Vec<&dyn rusqlite::ToSql> = vec![&session_id, &index];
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
        index: i64,
        kind: Kind,
        content: &serde_json::Value,
    ) -> anyhow::Result<()> {
        conn.execute(
            "INSERT INTO messages
                 (session_id, [index], kind, content, display, call_id, turn, step, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, ?6)",
            params![
                session_id,
                index,
                kind.as_str(),
                wire_item(kind, content).map(|item| item.to_string()),
                serde_json::to_string(&display_content(content))?,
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
        for (index, kind) in [
            (1, "instructions"),
            (3, "agents_md"),
            (4, "index"),
            (5, "info"),
        ] {
            let taken: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages\n                  WHERE session_id = ?1 AND [index] = ?2 AND kind = ?3)",
                params![session_id, index, kind],
                |r| r.get(0),
            )?;
            if taken {
                anyhow::bail!(
                    "session {session_id} already has a head row at {index} ({kind}); context is \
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
                "SELECT display FROM messages WHERE session_id = ?1 AND [index] = 2 AND kind = 'tools'",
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
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id = ?1 AND [index] = 2 AND kind = 'tools')",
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
        let index: i64 = conn.query_row(
            "INSERT INTO drafts
                 (session_id, item_id, turn, step, [index], part, text, summary, updated_at)
             VALUES (
                ?1,
                ?2,
                ?3,
                ?4,
                -- The first row after the head, or after the last reservation.
                (SELECT MAX(COALESCE((SELECT MAX([index]) FROM messages WHERE session_id = ?1), 5),
                            COALESCE((SELECT MAX([index]) FROM drafts  WHERE session_id = ?1), 5)) + 1),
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
             RETURNING [index]",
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
        Ok(index)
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

    /// Closes every step an earlier run left incomplete, oldest first.
    ///
    /// # Invariant
    ///
    /// Runs before a row that is not a step's own row is appended: a synthesized answer
    /// written after the next user row would stand between a call and the output it is
    /// owed, and a provider refuses a request carrying such a call
    /// (`No tool output found for tool call`). Every repair is `repair_step_conn`'s, so
    /// there is no second repair. See `docs/notes/server-store.md`.
    fn repair_incomplete_conn(
        conn: &rusqlite::Connection,
        session_id: i64,
    ) -> anyhow::Result<usize> {
        let ids: Vec<i64> = {
            let mut statement = conn.prepare(
                "SELECT id FROM steps WHERE session_id = ?1 AND completed = 0 ORDER BY id",
            )?;
            let rows = statement.query_map(params![session_id], |row| row.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut repaired = 0;
        for id in ids {
            repaired += Self::repair_step_conn(conn, id)?;
        }
        Ok(repaired)
    }

    /// Opens one step, closing whatever a previous run left incomplete first.
    pub fn begin_step(&self, session_id: i64, turn: u64, step: u32) -> anyhow::Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        Self::repair_incomplete_conn(&tx, session_id)?;
        tx.execute(
            "INSERT INTO steps (session_id, turn, step, completed, created_at)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![
                session_id,
                i64::try_from(turn)?,
                i64::from(step),
                now_millis()
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The incomplete steps a startup repair can change, oldest first.
    pub fn incomplete_steps(&self) -> anyhow::Result<Vec<(i64, i64, String)>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT st.id, s.id, s.name FROM steps st JOIN sessions s ON s.id = st.session_id
             WHERE st.completed = 0 ORDER BY st.session_id, st.id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Repairs one step and marks it complete only after every repair invariant holds.
    pub fn repair_step(&self, step_id: i64) -> anyhow::Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let repaired = Self::repair_step_conn(&tx, step_id)?;
        tx.commit()?;
        Ok(repaired)
    }

    fn repair_step_conn(conn: &rusqlite::Connection, step_id: i64) -> anyhow::Result<usize> {
        let (session_id, turn, step, end_index, completed): (i64, i64, i64, Option<i64>, bool) =
            conn.query_row(
                "SELECT session_id, turn, step, end_index, completed FROM steps WHERE id = ?1",
                params![step_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get::<_, i64>(4)? != 0,
                    ))
                },
            )?;
        if completed {
            return Ok(0);
        }
        let last_index: i64 = conn.query_row(
            "SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        let mut repaired = 0;

        let drafts: Vec<(String, i64, u64, String, String, String)> = {
            let mut statement = conn.prepare(
                "SELECT item_id, [index], turn, part, text, summary FROM drafts
                 WHERE session_id = ?1 AND turn = ?2 AND step = ?3
                 ORDER BY ([index] = 0), [index], updated_at, item_id",
            )?;
            let rows = statement.query_map(params![session_id, turn, step], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?.max(0) as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (item_id, at, draft_turn, part, text, summary) in drafts {
            if Self::settle_draft_conn(
                conn,
                session_id,
                at,
                &item_id,
                draft_turn,
                step.max(0) as u64,
                &part,
                &text,
                &summary,
            )? {
                repaired += 1;
            }
        }
        conn.execute(
            "DELETE FROM drafts WHERE session_id = ?1 AND turn = ?2 AND step = ?3",
            params![session_id, turn, step],
        )?;

        let calls: Vec<(String, String)> = {
            let mut statement = conn.prepare(
                "SELECT c.call_id, c.display FROM messages c
                 WHERE c.session_id = ?1 AND c.turn = ?2 AND c.step = ?3
                   AND c.kind = 'tool_call' AND c.call_id IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM messages r
                                   WHERE r.session_id = c.session_id AND r.kind = 'tool_result'
                                     AND r.call_id = c.call_id)
                 ORDER BY c.[index]",
            )?;
            let rows = statement.query_map(params![session_id, turn, step], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (call_id, display) in calls {
            let call: serde_json::Value = serde_json::from_str(&display).unwrap_or_default();
            let payload = interrupted_result(&call_id, &call);
            Self::append_message_conn(conn, session_id, Kind::ToolResult, &payload)?;
            conn.execute(
                "UPDATE tool_calls SET output = ?1, status = 'cancelled', finished_at = ?2
                 WHERE session_id = ?3 AND call_id = ?4",
                params![interrupted_call(), now_millis(), session_id, call_id],
            )?;
            repaired += 1;
        }

        let wire_rows: Vec<(i64, String, String)> = {
            let mut statement = conn.prepare(
                "SELECT id, kind, display FROM messages
                 WHERE session_id = ?1 AND turn = ?2 AND step = ?3 AND content IS NULL ORDER BY id",
            )?;
            let rows = statement.query_map(params![session_id, turn, step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut wire_updates = Vec::new();
        for (id, kind, display) in wire_rows {
            let value: serde_json::Value = serde_json::from_str(&display).unwrap_or_default();
            let Some(content) = Kind::parse(&kind).and_then(|kind| wire_item(kind, &value)) else {
                continue;
            };
            wire_updates.push((
                id,
                content.to_string(),
                value
                    .get("call_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            ));
        }
        let reasoning: Vec<(i64, String)> = {
            let mut statement = conn.prepare(
                "SELECT id, content FROM messages
                 WHERE session_id = ?1 AND turn = ?2 AND step = ?3 AND kind = 'reasoning'
                   AND content IS NOT NULL AND json_extract(content, '$.type') = 'reasoning'
                   AND (COALESCE(json_type(content, '$.content'), '') <> 'array'
                     OR COALESCE(json_type(content, '$.summary'), '') <> 'array')",
            )?;
            let rows = statement.query_map(params![session_id, turn, step], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let update_guard = !wire_updates.is_empty() || !reasoning.is_empty();
        if update_guard {
            conn.execute("DROP TRIGGER IF EXISTS context_no_update", [])?;
        }
        for (id, content, call_id) in wire_updates {
            conn.execute(
                "UPDATE messages SET content = ?1, call_id = ?2 WHERE id = ?3",
                params![content, call_id, id],
            )?;
            repaired += 1;
        }
        for (id, content) in reasoning {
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
            repaired += 1;
        }
        if update_guard {
            conn.execute_batch(TRIGGERS)?;
        }

        let drafts_left: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM drafts WHERE session_id = ?1 AND turn = ?2 AND step = ?3)",
            params![session_id, turn, step],
            |row| row.get(0),
        )?;
        let calls_left: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages c
             WHERE c.session_id = ?1 AND c.turn = ?2 AND c.step = ?3
               AND c.kind = 'tool_call' AND c.call_id IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM messages r
                              WHERE r.session_id = c.session_id AND r.kind = 'tool_result'
                                AND r.call_id = c.call_id))",
            params![session_id, turn, step],
            |row| row.get(0),
        )?;
        let wire_left: Vec<(i64, String, String)> = {
            let mut statement = conn.prepare(
                "SELECT id, kind, display FROM messages
                 WHERE session_id = ?1 AND turn = ?2 AND step = ?3 AND content IS NULL ORDER BY id",
            )?;
            let rows = statement.query_map(params![session_id, turn, step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (_, kind, display) in wire_left {
            let value: serde_json::Value = serde_json::from_str(&display).unwrap_or_default();
            if Kind::parse(&kind)
                .and_then(|kind| wire_item(kind, &value))
                .is_some()
            {
                anyhow::bail!("step {step_id} still has a row without its wire item");
            }
        }
        let reasoning_left: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages
             WHERE session_id = ?1 AND turn = ?2 AND step = ?3 AND kind = 'reasoning'
               AND content IS NOT NULL AND json_extract(content, '$.type') = 'reasoning'
               AND (COALESCE(json_type(content, '$.content'), '') <> 'array'
                 OR COALESCE(json_type(content, '$.summary'), '') <> 'array'))",
            params![session_id, turn, step],
            |row| row.get(0),
        )?;
        if drafts_left || calls_left || reasoning_left {
            anyhow::bail!("step {step_id} still has unfinished transcript repair");
        }
        let current_last: i64 = conn.query_row(
            "SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        let final_end = end_index.unwrap_or(last_index).max(current_last);
        conn.execute(
            "UPDATE steps SET end_index = ?2, completed = 1 WHERE id = ?1",
            params![step_id, final_end],
        )?;
        Ok(repaired)
    }

    fn settle_draft_conn(
        conn: &rusqlite::Connection,
        session_id: i64,
        at: i64,
        item_id: &str,
        turn: u64,
        step: u64,
        part: &str,
        text: &str,
        summary: &str,
    ) -> anyhow::Result<bool> {
        if text.trim().is_empty() && summary.trim().is_empty() {
            return Ok(false);
        }
        let Some((kind, payload)) = draft_row(part, item_id, turn, step, text, summary) else {
            return Ok(false);
        };
        if at > 0 {
            match Self::append_message_at_conn(conn, session_id, at, kind, &payload) {
                Ok(()) => return Ok(true),
                Err(e) => tracing::warn!(
                    session = session_id, index = at, error = %e,
                    "a draft's reserved row could not be written; appending it"
                ),
            }
        }
        Self::append_message_conn(conn, session_id, kind, &payload)?;
        Ok(true)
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
            "SELECT display FROM messages WHERE session_id = ?1 AND kind = 'text' ORDER BY [index]",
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
               AND live_compact_origin_index IS NOT NULL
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
                               AND live_compact_origin_index IS NOT NULL
                               AND live_compact_baseline_tokens IS NOT NULL)
                AND NOT EXISTS (SELECT 1 FROM pending_tasks
                                 WHERE session = ?1 AND kind = 'inject'
                                   AND json_extract(payload, '$.live_compact') IS NOT NULL)",
            params![
                session,
                serde_json::to_string(&json!({
                    "session": session,
                    "message": message,
                    "by": BY_HARNESS,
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
            "SELECT COALESCE(MAX([index]), 0) FROM messages
              WHERE session_id = ?1 AND kind <> 'tool_call'",
            params![session_id],
            |row| row.get(0),
        )?;
        // Zero rows is a session that has not spoken: nothing is held back.
        tx.execute(
            "UPDATE sessions SET live_compact_origin_index = ?2,
                    live_compact_baseline_tokens = CASE WHEN ?3 > 0 THEN ?3 ELSE NULL END
             WHERE id = ?1 AND live_compact_origin_index IS NULL",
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
        let (call_index, call_display, call_turn, call_step) = tx.query_row(
            "SELECT [index], display, turn, step FROM messages
             WHERE session_id = ?1 AND kind = 'tool_call' AND call_id = ?2
             ORDER BY [index] DESC LIMIT 1",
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
        let Some(segment_after_index) = bounds.segment_after else {
            return Ok(crate::live_compact::Commit::Nothing(
                "No compaction checkpoint has been opened for this session: nothing was \
                 compacted, and the history is untouched."
                    .to_string(),
            ));
        };
        let Some(round) =
            crate::live_compact::ordinary_round(&tx, session_id, segment_after_index)?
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
            "SELECT MAX([index]) FROM messages
              WHERE session_id = ?1 AND kind = ?2 AND [index] > ?3",
            params![
                session_id,
                crate::live_compact::REQUEST_KIND,
                bounds.last_result_index.unwrap_or(0)
            ],
            |row| row.get(0),
        )?;

        // The reasoning this step reached the call by, plus the call and its result:
        // rows a later checkpoint still has to send.
        let mut statement = tx.prepare(
            "SELECT [index] FROM messages
             WHERE session_id = ?1 AND kind = 'reasoning'
               AND [index] > ?2 AND [index] < ?3 AND turn IS ?4 AND step IS ?5
             ORDER BY [index]",
        )?;
        let rows = statement.query_map(
            params![
                session_id,
                segment_after_index,
                call_index,
                call_turn,
                call_step
            ],
            |row| row.get::<_, i64>(0),
        )?;
        let mut artifacts = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        artifacts.push(call_index);

        let result_index = Self::append_message_conn(&tx, session_id, Kind::ToolResult, content)?;
        tx.execute(
            "INSERT INTO live_compact_checkpoints
             (session_id, segment_after_index, request_index, round_start_index,
              cutoff_index, result_index, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session_id,
                segment_after_index,
                asked.unwrap_or(call_index),
                round.start_index,
                round.cutoff_index,
                result_index,
                now_millis()
            ],
        )?;
        let checkpoint_id = tx.last_insert_rowid();
        artifacts.push(result_index);
        for message_index in artifacts {
            tx.execute(
                "INSERT INTO live_compact_artifacts (session_id, message_index, checkpoint_id)
                 VALUES (?1, ?2, ?3)",
                params![session_id, message_index, checkpoint_id],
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
                result_index,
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
        let upto_index = self.last_index(session_id)?;
        let session_key: String = self.lock().query_row(
            "SELECT session_key FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        let memory = match mode {
            crate::live_compact::CompactMode::Mask => {
                Some(self.memory_view(session_id, upto_index)?)
            }
            crate::live_compact::CompactMode::Cut => None,
        };
        Ok(crate::llm::RequestSource {
            db_path: self.path.clone(),
            session_id,
            session_key,
            upto_index,
            store: self.clone(),
            mode,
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
                  ORDER BY [index] DESC LIMIT 1",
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

    /// The boundary row a request needs when the transcript ends on the model's own words.
    ///
    /// # Invariant
    ///
    /// One row at most, and only when `answerable_tail` says the tail is the model's:
    /// what it appends is a user turn, so the check after it finds a tail to answer.
    /// The row is appended, never synthesised while a body is written, so the next
    /// request replays it like any other. See `docs/notes/server-store.md`.
    pub fn fill_resume_mark(&self, session_id: i64) -> anyhow::Result<Option<(i64, String)>> {
        if self.answerable_tail(session_id)? {
            return Ok(None);
        }
        let text = crate::prompts::shared().render(crate::prompts::RESUME_MARK, &[]);
        if text.trim().is_empty() {
            tracing::warn!(
                session = session_id,
                "the transcript stops on the model's own words, and this home has no resume mark to fill"
            );
            return Ok(None);
        }
        let index = self.append_message(
            session_id,
            Kind::ThinkingMark,
            &json!({"text": text.clone()}),
        )?;
        Ok(Some((index, text)))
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

    /// The output and status of a result row a command stored itself, by index.
    ///
    /// # Invariant
    ///
    /// The output is read from the row's wire item, so a command that stored its own
    /// result is announced with the same provider projection the agent receives.
    pub fn stored_tool_result(
        &self,
        session_id: i64,
        index: i64,
    ) -> anyhow::Result<(String, bool)> {
        let (content, display): (String, String) = self.lock().query_row(
            "SELECT content, display FROM messages
             WHERE session_id = ?1 AND [index] = ?2 AND kind = 'tool_result'",
            params![session_id, index],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let value: serde_json::Value = serde_json::from_str(&content)?;
        let output =
            crate::tools::answer_text(value.get("output").unwrap_or(&serde_json::Value::Null));
        let display: serde_json::Value = serde_json::from_str(&display)?;
        let ok = display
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
        let index: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX([index]), 0) + 1 FROM events",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let at = now_millis();
        let payload = serde_json::to_string(payload)?;
        conn.execute(
            "INSERT INTO events (session_id, [index], kind, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, index, kind, payload.clone(), at],
        )?;
        Ok(EventRow {
            id: conn.last_insert_rowid(),
            index,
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
    /// `after` is exclusive and is the log's `id`, never `index`: the id is monotonic over
    /// the table where `index` is per session, and a filter is applied on the way out.
    /// `include_unscoped` keeps rows that belong to no session alongside the
    /// named one: an implicit caller filter must not hide harness-wide news.
    pub fn events_after(
        &self,
        after: i64,
        kind: Option<&str>,
        session: Option<i64>,
        include_unscoped: bool,
        limit: u32,
    ) -> anyhow::Result<Vec<EventRow>> {
        let conn = self.lock();
        // Optional OR filters hide columns from SQLite's planner. Name only
        // stated filters so monitor sweeps seek their kind.
        let mut sql = String::from(
            "SELECT id, [index], session_id, kind, payload, created_at FROM events WHERE id > ?",
        );
        let mut values = vec![rusqlite::types::Value::Integer(after)];
        if let Some(kind) = kind {
            sql.push_str(" AND kind = ?");
            values.push(rusqlite::types::Value::Text(kind.to_string()));
        }
        if let Some(session) = session {
            if include_unscoped {
                sql.push_str(" AND (session_id = ? OR session_id IS NULL)");
            } else {
                sql.push_str(" AND session_id = ?");
            }
            values.push(rusqlite::types::Value::Integer(session));
        }
        sql.push_str(" ORDER BY id ASC LIMIT ?");
        values.push(rusqlite::types::Value::Integer(i64::from(limit)));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |r| {
                Ok(EventRow {
                    id: r.get(0)?,
                    index: r.get(1)?,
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
    /// A checkpoint, an artifact and the origin are indexes of a transcript that no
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
            "UPDATE sessions SET live_compact_origin_index = NULL,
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
    /// "Rows but no `text` row" means an emptied session, not the lineage its note
    /// opens; a fresh session keeps its checkpoint. A delivered turn message clears
    /// the dream mute, while a context-only first prompt writes it. Both change the
    /// mute in this transaction, never at queue acceptance. See `server-dream.md`.
    fn append_user_conn(
        &self,
        tx: &rusqlite::Transaction<'_>,
        session_id: i64,
        expanded: &crate::meta::Expanded,
        kind: Kind,
        mute_keepalive: bool,
        render: Option<&ToolResultRender>,
    ) -> anyhow::Result<i64> {
        // An earlier run's step is closed first: a user row may not stand between a call and its answer.
        Self::repair_incomplete_conn(tx, session_id)?;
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
        let index = Self::append_message_conn(tx, session_id, kind, &user_row(expanded, render))?;
        let keepalive_handoff_at = mute_keepalive.then(now_millis);
        tx.execute(
            "UPDATE sessions SET keepalive_handoff_at = ?2 WHERE id = ?1",
            params![session_id, keepalive_handoff_at],
        )?;
        Ok(index)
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
        render: Option<&ToolResultRender>,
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
        let index = self.append_user_conn(&tx, session_id, expanded, Kind::Text, false, render)?;
        tx.commit()?;
        Ok((
            id,
            OperatorRows {
                lines: vec![OperatorLine {
                    text: expanded.text.clone(),
                    injected: expanded.harness,
                    render: render.cloned(),
                }],
                index,
            },
        ))
    }

    /// Writes a user row into a session's context without opening a turn.
    ///
    /// # Invariant
    ///
    /// `continue=false` is context only: the row lands where a user message
    /// would, and the caller decides what runs next. No turn row is written. A
    /// first prompt is the handoff endpoint, so it mutes keepalive until a real
    /// message starts another turn.
    pub fn append_context(
        &self,
        session_id: i64,
        expanded: &crate::meta::Expanded,
        first_prompt: bool,
        render: Option<&ToolResultRender>,
    ) -> anyhow::Result<OperatorRows> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let kind = if first_prompt {
            Kind::Text
        } else {
            Kind::Inject
        };
        let index = self.append_user_conn(&tx, session_id, expanded, kind, first_prompt, render)?;
        tx.commit()?;
        Ok(OperatorRows {
            lines: vec![OperatorLine {
                text: expanded.text.clone(),
                injected: expanded.harness,
                render: render.cloned(),
            }],
            index,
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
        render: Option<&ToolResultRender>,
    ) -> anyhow::Result<OperatorRows> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        Self::reset_live_compact_lineage(&tx, session_id)?;
        let index = self.append_user_conn(&tx, session_id, expanded, Kind::Text, false, render)?;
        tx.commit()?;
        Ok(OperatorRows {
            lines: vec![OperatorLine {
                text: expanded.text.clone(),
                injected: expanded.harness,
                render: render.cloned(),
            }],
            index,
        })
    }

    /// The newest copy this home holds for `path`, and the type it was read as.
    ///
    /// # Invariant
    ///
    /// The newest row answers, not the oldest: a rewritten file mints a new copy, so a
    /// lookup that walked back would offer an attachment nothing was sent with.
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

    /// Records one attachment copy, returning the id a message names it by.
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

    /// Forgets a copy that could not be written, so no row names a missing attachment.
    pub fn drop_picture(&self, id: i64) {
        let conn = self.lock();
        if let Err(e) = conn.execute("DELETE FROM pictures WHERE id = ?1", params![id]) {
            tracing::warn!(id, error = %e, "cannot drop an attachment copy that was never written");
        }
    }

    /// Delivers the inbox in one transaction: what it wrote, and what it leaves.
    ///
    /// # Invariant
    ///
    /// Answers the operator's lines the way `begin_turn` does, so the caller
    /// publishes them before their position. A terminal inject (a context-only
    /// first prompt, a `continue=false` context notice) comes first and ends the
    /// turn after its write; stale asks are dropped. At a turn's own end a message
    /// that owes a turn is not delivered: the ending turn only states it is owed.
    pub fn deliver_pending(
        &self,
        session_id: i64,
        session: &str,
        live_compact: bool,
        compact_mode: crate::live_compact::CompactMode,
        boundary: Boundary,
    ) -> anyhow::Result<Delivered> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let tasks = {
            let mut stmt = tx.prepare(
                "SELECT id, payload, created_at FROM pending_tasks
                 WHERE session = ?1 AND kind = 'inject'
                 ORDER BY CASE
                     WHEN json_extract(payload, '$.continue') = 0
                      AND (json_extract(payload, '$.first_prompt') = 1
                           OR json_extract(payload, '$.context_notice') IS NOT NULL) THEN 0
                     ELSE 1
                 END, id",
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
        // What was written, and the lines the caller publishes first.
        let mut delivered = Delivered::default();
        for (id, payload, written_at) in tasks {
            let payload: serde_json::Value = serde_json::from_str(&payload)?;
            if payload
                .get("context_written")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                // A live turn's finish deletes the marker; an idle sweep deletes it here.
                let active_turn: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pending_tasks
                                   WHERE session = ?1 AND kind = 'turn')",
                    params![session],
                    |row| row.get(0),
                )?;
                if !active_turn {
                    tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
                }
                delivered.end_turn = true;
                break;
            }
            if boundary == Boundary::TurnEnd && crate::inbox::inject_owes_turn(&payload) {
                // A message that owes a turn is that turn's, not a step of this one.
                delivered.owed = true;
                continue;
            }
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
            let continue_turn = payload
                .get("continue")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let kind = if first_prompt {
                Kind::Text
            } else {
                Kind::Inject
            };
            let context_only_first = first_prompt && !continue_turn;
            let terminal_notice = !continue_turn && payload.get("context_notice").is_some();
            let ends_turn = context_only_first || terminal_notice;
            let render = payload
                .get("render")
                .cloned()
                .and_then(|render| serde_json::from_value::<ToolResultRender>(render).ok())
                .or_else(|| {
                    (kind == Kind::Inject && expanded.harness)
                        .then(|| injected_tool_result(&expanded.text, &format!("pending:{id}")))
                        .flatten()
                });
            delivered.rows.index = self.append_user_conn(
                &tx,
                session_id,
                &expanded,
                kind,
                context_only_first,
                render.as_ref(),
            )?;
            delivered.rows.lines.push(OperatorLine {
                text: expanded.text.clone(),
                injected: expanded.harness || render.is_some(),
                render,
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
            if ends_turn {
                // The marker survives a crash: the resumed turn ends without requesting.
                let mut marker = payload.clone();
                marker["context_written"] = serde_json::json!(true);
                tx.execute(
                    "UPDATE pending_tasks SET payload = ?2 WHERE id = ?1",
                    params![id, serde_json::to_string(&marker)?],
                )?;
            } else {
                tx.execute("DELETE FROM pending_tasks WHERE id = ?1", params![id])?;
            }
            // The oldest wait is the one the operator felt.
            let age = now_millis() - written_at;
            if delivered.count == 0 || age > delivered.waited_ms {
                delivered.waited_ms = age;
            }
            delivered.count += 1;
            if context_only_first {
                // A handoff reset makes outstanding measurements and checkpoint asks stale.
                tx.execute(
                    "DELETE FROM pending_tasks
                     WHERE session = ?1 AND kind = 'inject'
                       AND (json_extract(payload, '$.context_notice') IS NOT NULL
                            OR json_extract(payload, '$.live_compact') IS NOT NULL)",
                    params![session],
                )?;
            }
            if ends_turn {
                delivered.end_turn = true;
                break;
            }
        }
        tx.commit()?;
        Ok(delivered)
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
                "UPDATE sessions SET monitor_index = ?2 WHERE id = ?1",
                params![session_id, now_millis()],
            )?;
            tx.execute(
                "UPDATE sessions
                    SET monitor_index = COALESCE((SELECT MAX(m.[index]) FROM messages m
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
            // A resumable cancel keeps the marker so the next start ends without a request.
            tx.execute(
                "DELETE FROM pending_tasks
                 WHERE session = ?1 AND kind = 'inject'
                   AND json_extract(payload, '$.context_written') = 1",
                params![session],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads pending rows by one SQL statement: the readers below differ only in the
    /// filter they state.
    fn read_pending(
        conn: &rusqlite::Connection,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> anyhow::Result<Vec<PendingTask>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map(params, |r| {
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

    /// Everything left undone, oldest first.
    pub fn pending_tasks(&self) -> anyhow::Result<Vec<PendingTask>> {
        let conn = self.lock();
        Self::read_pending(
            &conn,
            "SELECT id, session, kind, payload, created_at FROM pending_tasks ORDER BY id",
            &[],
        )
    }

    /// Every pending row of one session, oldest first.
    ///
    /// # Invariant
    ///
    /// What a claim reads under the session's gate: the sweep that asked for it
    /// grouped a snapshot taken earlier, which a concurrent delivery or `finish_turn`
    /// may have emptied. See `claim_recovery`.
    pub fn pending_tasks_of(&self, session: &str) -> anyhow::Result<Vec<PendingTask>> {
        let conn = self.lock();
        Self::read_pending(
            &conn,
            "SELECT id, session, kind, payload, created_at FROM pending_tasks
              WHERE session = ?1 ORDER BY id",
            &[&session],
        )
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
        Self::read_pending(
            &conn,
            "SELECT id, session, kind, payload, created_at FROM pending_tasks
              WHERE session = ?1 AND kind = 'inject' ORDER BY id",
            &[&session],
        )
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
        // Whether the channel survives command exit and successful `until` matches.
        persistent: bool,
        // Whether this channel is detached from this server for its whole life.
        detached: bool,
    ) -> anyhow::Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO channels (session, path, program, remote, dir, pid, started_at, \
             relay_pid, relay_started_at, persistent, detached)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
                persistent,
                detached,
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
        persistent: bool,
        detached: bool,
    ) -> anyhow::Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO channels (session, path, program, remote, dir, pid, started_at, \
             persistent, detached)
             VALUES (?1, ?2, ?3, ?4, '', 0, ?5, ?6, ?7)",
            params![
                session,
                path,
                program,
                remote,
                now_millis(),
                persistent,
                detached
            ],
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
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, keep_alive, relay_pid, relay_started_at, start_error, persistent, detached, input_closed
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
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, keep_alive, relay_pid, relay_started_at, start_error, persistent, detached, input_closed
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
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, keep_alive, relay_pid, relay_started_at, start_error, persistent, detached, input_closed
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
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, wait_marker, until_sentinel, keep_alive, relay_pid, relay_started_at, start_error, persistent, detached, input_closed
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

    /// Records that this channel's stdin ended with its one write; nothing clears it.
    pub fn set_channel_input_closed(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET input_closed = 1 WHERE id = ?1",
            params![id],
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
    /// start may adopt. A channel started detached is not marked: it is not the next
    /// start's to adopt.
    pub fn mark_keep_alive(&self) -> anyhow::Result<usize> {
        Ok(self
            .lock()
            .execute("UPDATE channels SET keep_alive = 1 WHERE detached = 0", [])?)
    }

    /// Clears the flag on one channel: the relay was adopted, or the channel ended.
    ///
    /// # Invariant
    ///
    /// Adoption is what clears it, so a second start does not offer the same relay
    /// again. A row that ends takes its flag with it either way.
    pub fn clear_keep_alive(&self, id: i64) -> anyhow::Result<()> {
        self.lock().execute(
            "UPDATE channels SET keep_alive = 0 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// The channels a `cancel --keep_alive` asks the next start to adopt; not a detached one.
    pub fn kept_channels(&self) -> anyhow::Result<Vec<ChannelRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, path, program, remote, dir, pid, started_at, upto, wrote_at, \
             wait_marker, until_sentinel, keep_alive, relay_pid, relay_started_at, start_error, \
             persistent, detached
             FROM channels WHERE keep_alive = 1 AND detached = 0 ORDER BY id",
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
    /// The id is the job, so this is an upsert. Every statement bumps `generation`, telling a wait armed for the old row to stop; `created_at` keeps the first statement's value. `cmds` holds all the commands a fire needs. `window_ms` sits beside the instant it opens; `None` never stops owing the fire.
    pub fn set_schedule(
        &self,
        session: &str,
        id: &str,
        fire_at: i64,
        window_ms: Option<i64>,
        days: i64,
        action: &crate::subscriptions::Action,
    ) -> anyhow::Result<crate::schedule::ScheduleRow> {
        let cmds = serde_json::to_string(action)?;
        let now = now_millis();
        self.lock().execute(
            "INSERT INTO schedules (id, session, generation, fire_at, window_ms, days, cmds, \
             created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT (id) DO UPDATE SET session = ?2, generation = generation + 1, \
             fire_at = ?3, window_ms = ?4, days = ?5, cmds = ?6, updated_at = ?7",
            params![id, session, fire_at, window_ms, days, cmds, now],
        )?;
        self.schedule(id)?
            .ok_or_else(|| anyhow::anyhow!("schedule {id:?} was written and is not there"))
    }

    /// Every job this home holds, the next one due first.
    pub fn schedules(&self) -> anyhow::Result<Vec<crate::schedule::ScheduleRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, session, generation, fire_at, window_ms, days, cmds, created_at, updated_at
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
            "SELECT id, session, generation, fire_at, window_ms, days, cmds, created_at, updated_at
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

    // -- state -------------------------------------------------------------

    /// Saves one state row, answering the rev it now holds, or `None` when
    /// `expected` did not match the stored row.
    ///
    /// # Invariant
    ///
    /// `expected` is a compare-and-swap: `Some(rev)` writes only while the row is at
    /// that rev, and `0` names a key that is not there yet. `None` writes always.
    /// Every write bumps `rev`, so two writers cannot both pass the same check.
    pub fn state_set(
        &self,
        namespace: &str,
        session: &str,
        key: &str,
        value: &str,
        expected: Option<i64>,
    ) -> anyhow::Result<Option<i64>> {
        let now = now_millis();
        let conn = self.lock();
        let rev = match expected {
            None => conn.query_row(
                "INSERT INTO state (namespace, session, key, value, rev, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)
                 ON CONFLICT (namespace, session, key) DO UPDATE SET
                     value = excluded.value, rev = state.rev + 1,
                     updated_at = excluded.updated_at
                 RETURNING rev",
                params![namespace, session, key, value, now],
                |row| row.get::<_, i64>(0),
            ),
            Some(rev) => conn.query_row(
                "INSERT INTO state (namespace, session, key, value, rev, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)
                 ON CONFLICT (namespace, session, key) DO UPDATE SET
                     value = excluded.value, rev = state.rev + 1,
                     updated_at = excluded.updated_at
                 WHERE state.rev = ?6
                 RETURNING rev",
                params![namespace, session, key, value, now, rev],
                |row| row.get::<_, i64>(0),
            ),
        }
        .optional()?;
        Ok(rev)
    }

    /// One state row, when the key holds one.
    pub fn state_get(
        &self,
        namespace: &str,
        session: &str,
        key: &str,
    ) -> anyhow::Result<Option<crate::state::Row>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT namespace, session, key, value, rev, updated_at FROM state
              WHERE namespace = ?1 AND session = ?2 AND key = ?3",
        )?;
        let row = statement
            .query_row(params![namespace, session, key], state_row)
            .optional()?;
        Ok(row)
    }

    /// Every row one namespace holds for one scope, in key order.
    pub fn state_rows(
        &self,
        namespace: &str,
        session: &str,
    ) -> anyhow::Result<Vec<crate::state::Row>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT namespace, session, key, value, rev, updated_at FROM state
              WHERE namespace = ?1 AND session = ?2 ORDER BY key",
        )?;
        let rows = statement
            .query_map(params![namespace, session], state_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drops every row whose key is `key` or under it (`''` drops the namespace);
    /// answers how many went.
    pub fn state_delete(&self, namespace: &str, session: &str, key: &str) -> anyhow::Result<usize> {
        let deleted = self.lock().execute(
            "DELETE FROM state
              WHERE namespace = ?1 AND session = ?2
                AND (?3 = '' OR key = ?3
                     OR substr(key, 1, length(?3) + 1) = ?3 || '/')",
            params![namespace, session, key],
        )?;
        Ok(deleted)
    }

    // -- model aliases -----------------------------------------------------

    /// Registers one model's habitual argument name for one tool's parameter.
    ///
    /// # Invariant
    ///
    /// One alias per (model, tool, parameter): a second registration overwrites
    /// the first, never accumulates. The table's UNIQUE (model, tool, alias) is
    /// the second belt -- one name cannot point at two parameters of one tool --
    /// and a collision surfaces as an error the command answers, not a row.
    pub fn set_model_alias(
        &self,
        model: &str,
        tool: &str,
        parameter: &str,
        alias: &str,
    ) -> anyhow::Result<()> {
        self.lock().execute(
            "INSERT INTO model_aliases (model, tool, parameter, alias)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (model, tool, parameter) DO UPDATE SET alias = excluded.alias",
            params![model, tool, parameter, alias],
        )?;
        Ok(())
    }

    /// Every alias registered for one model, in tool then parameter order.
    pub fn model_aliases(&self, model: &str) -> anyhow::Result<Vec<crate::aliases::Alias>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT model, tool, parameter, alias FROM model_aliases
              WHERE model = ?1 ORDER BY tool, parameter",
        )?;
        let rows = statement
            .query_map(params![model], alias_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every alias this home holds, in model then tool then parameter order.
    pub fn all_model_aliases(&self) -> anyhow::Result<Vec<crate::aliases::Alias>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT model, tool, parameter, alias FROM model_aliases
              ORDER BY model, tool, parameter",
        )?;
        let rows = statement
            .query_map([], alias_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Drops one (model, tool, parameter) registration; answers whether a row went.
    pub fn del_model_alias(
        &self,
        model: &str,
        tool: &str,
        parameter: &str,
    ) -> anyhow::Result<bool> {
        let deleted = self.lock().execute(
            "DELETE FROM model_aliases WHERE model = ?1 AND tool = ?2 AND parameter = ?3",
            params![model, tool, parameter],
        )?;
        Ok(deleted > 0)
    }
}

/// One state row, as both readings of the table map it.
fn state_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::state::Row> {
    Ok(crate::state::Row {
        namespace: row.get(0)?,
        session: row.get(1)?,
        key: row.get(2)?,
        value: row.get(3)?,
        rev: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/// One model alias row, as both readings of the table map it.
fn alias_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::aliases::Alias> {
    Ok(crate::aliases::Alias {
        model: row.get(0)?,
        tool: row.get(1)?,
        parameter: row.get(2)?,
        alias: row.get(3)?,
    })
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
        window_ms: row.get(4)?,
        days: row.get(5)?,
        cmds: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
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

/// Which boundary an inbox delivery stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// A step boundary inside a turn: every row is folded into the running turn.
    Step,
    /// The turn's own end: a message that owes a turn is left pending for it.
    TurnEnd,
}

/// What one inbox delivery wrote, and what it leaves owed.
#[derive(Debug, Clone, Default)]
pub struct Delivered {
    /// How many rows were written into the transcript.
    pub count: usize,
    /// How long the oldest delivered row had waited, in milliseconds.
    pub waited_ms: i64,
    /// The operator's lines, to announce before their position.
    pub rows: OperatorRows,
    /// A terminal inject wrote what ends the turn: no request may follow.
    pub end_turn: bool,
    /// A message that owes a turn is left in the inbox for that turn.
    pub owed: bool,
}

/// The operator's own lines a transaction wrote, and where the transcript ended.
///
/// # Invariant
///
/// One publisher for both live and replayed rows: `commands::row_event` draws such
/// a row as `ResponsePart::Input`, or as the stored tool-result rendering when the
/// line carries one, so a caller publishes these lines and only then announces
/// `index`. A window reads the announcement as "this row is drawn".
#[derive(Debug, Clone, Default)]
pub struct OperatorRows {
    /// The lines, in the order they landed.
    pub lines: Vec<OperatorLine>,
    /// The index of the last row this transaction wrote.
    pub index: i64,
}

/// One line a transaction wrote, and whose words they are.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorLine {
    pub text: String,
    /// The harness's own words: drawn as its own block, never as the operator's.
    pub injected: bool,
    /// The original UI rendering, when a message is a late tool result.
    pub render: Option<ToolResultRender>,
}

/// The UI description of a tool result carried by an injected message.
///
/// # Invariant
///
/// The provider receives the row's user-role message with a harness wrapper added at
/// projection time; the UI uses this projection directly. The canonical display text
/// stays unchanged.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolResultRender {
    pub call_id: String,
    pub tool: String,
    pub stream: protocol::ToolStream,
    pub text: String,
    pub head: protocol::Head,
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
    /// it but `mark_keep_alive` and `clear_keep_alive`.
    pub keep_alive: bool,
    /// Whether this channel was started detached, so no stop of this server ends it.
    ///
    /// # Invariant
    ///
    /// A startup property of the channel, not of a stop: written once by the start
    /// and kept for the channel's life. `stop_every` spares it, its relay is not
    /// armed into the server's life, and no adoption clears it.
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
    /// Whether the channel survives command exit and successful `until` matches.
    ///
    /// # Invariant
    ///
    /// Startup state, not a per-call option: every later call reads this value and no
    /// call changes it. A false value ends the channel on command exit or a reply match.
    pub persistent: bool,
    /// Whether this channel's stdin has been closed, which a non-persistent channel
    /// does with its one write.
    ///
    /// # Invariant
    ///
    /// Written once, by the call that ends the stream, and never cleared: a relay has
    /// no stdin to reopen, so a write to a closed channel would be dropped without a
    /// word. A call that carries `input` refuses instead.
    /// See `docs/notes/server-channel.md`.
    pub input_closed: bool,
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
        keep_alive: row.get::<_, i64>(12)? != 0,
        relay_pid: row.get(13)?,
        relay_started_at: row.get(14)?,
        start_error: row.get(15)?,
        persistent: row.get::<_, i64>(16)? != 0,
        detached: row.get::<_, i64>(17)? != 0,
        input_closed: row.get::<_, i64>(18)? != 0,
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
    /// Whether this session may control harness resources outside its namespace.
    pub harness_control: bool,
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
    /// The fields skills declare on `SessionConfig`, as JSON; `None` is none held.
    pub extensions: Option<String>,
    /// The skills this session imported, as a JSON array of `{name, path}`; `None`
    /// is a session that imported none.
    ///
    /// # Invariant
    ///
    /// The session layer of the skill walk, and this session's alone: an import
    /// shadows an installed name here and nowhere else. Published whole in the
    /// session's `state`, so the row's delta carries it without a second event.
    pub skills: Option<String>,
    /// When a client last watched this session, in epoch milliseconds.
    pub active_at: Option<i64>,
}

/// A dream clone: dreaming off, live compact explicitly off, the default mode.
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
    pub last_index: i64,
}

/// One session that stopped with an error, as `Store::failures` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub id: i64,
    pub name: String,
    /// The model the failed turn ran on, `provider/model_name`.
    pub model: String,
    /// The last row a monitor turn was given.
    pub monitor_index: i64,
    /// The session's newest row: this is what a monitor turn has not seen yet.
    pub last_index: i64,
}

/// One running request whose latest provider attempt failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    pub failure: Failure,
    pub event_id: i64,
    pub turn: i64,
    pub step: i64,
}

/// One row of the event log, as stored: `payload` JSON, parsed by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub id: i64,
    pub index: i64,
    pub session_id: Option<i64>,
    pub kind: String,
    pub payload: String,
    pub created_at: i64,
}

/// # Invariant
///
/// `status` and `last_index` come from the same snapshot: a reader is not told
/// about a session that moved on between the rows and the status. It is read in the same statement as `last_index`, so it is the session's
/// state at the moment the window was taken, not a later guess.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub last_index: i64,
    pub status: SessionStatus,
    pub messages: Vec<MessageRow>,
}

/// One row of the transcript, flattened for readers that are not the model.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MessageRow {
    pub index: i64,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Whether the harness wrote this row's words.
    pub harness: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub text: String,
    /// The paths this row's own text draws, where the server marked them.
    ///
    /// # Invariant
    ///
    /// Written with a result's text and read back beside it: a replay of a result
    /// carries the marks its row stored, and never reads the text for them again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<protocol::PathMark>,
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
    /// The structured summary of a command or its result, when the row kept one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<protocol::Head>,
    /// The original UI rendering of a tool result, when the row kept it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<ToolResultRender>,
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
    /// A harness-state command kept for history, never sent as a provider item.
    Command,
    /// The result of a stored harness-state command, never sent as a provider item.
    CommandResult,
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

/// The text of a stored assistant text row, or `None` for any other row.
///
/// # Invariant
///
/// The one reader of a `text` row's display both answer queries share: a row the
/// model did not write is not an answer, and a display that does not parse states
/// no text rather than a guess.
fn assistant_text(display: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(display).ok()?;
    if value.get("role").and_then(|v| v.as_str()) != Some("assistant") {
        return None;
    }
    value
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::to_string)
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
            Kind::Command => "command",
            Kind::CommandResult => "command_result",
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
            "command" => Some(Kind::Command),
            "command_result" => Some(Kind::CommandResult),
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
    pub(crate) fn parse(index: i64, kind: &str, content: &str) -> Self {
        let value: serde_json::Value =
            serde_json::from_str(content).unwrap_or(serde_json::Value::Null);
        let str_of = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
        let parsed_kind = Kind::parse(kind);
        let mut row = MessageRow {
            index,
            kind: kind.to_string(),
            role: None,
            harness: parsed_kind.is_some_and(|kind| said_by_harness(kind, &value)),
            call_id: None,
            name: None,
            text: String::new(),
            links: value
                .get("links")
                .and_then(|links| serde_json::from_value(links.clone()).ok())
                .unwrap_or_default(),
            step: value.get("step").and_then(|v| v.as_u64()),
            ok: None,
            elapsed_ms: None,
            started_at: None,
            item_id: str_of("item_id"),
            head: value
                .get("head")
                .cloned()
                .and_then(|head| serde_json::from_value(head).ok()),
            render: value
                .get("render")
                .cloned()
                .and_then(|render| serde_json::from_value(render).ok()),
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
                row.text = crate::tools::answer_text(
                    value.get("output").unwrap_or(&serde_json::Value::Null),
                );
                // Absent on a row written before the outcome was kept: a read
                // of an old transcript then says nothing, not a guess.
                row.ok = value.get("ok").and_then(|v| v.as_bool());
                row.elapsed_ms = value.get("elapsed_ms").and_then(|v| v.as_u64());
            }
            // The harness talking: a notice to the reader alone, an error to both.
            Some(Kind::Notice | Kind::ThinkingMark | Kind::Inject | Kind::Error) => {
                row.text = str_of("text").unwrap_or_default()
            }
            Some(Kind::Command | Kind::CommandResult) => {
                row.call_id = str_of("call_id");
                row.text = str_of("text").unwrap_or_default();
                row.ok = value.get("ok").and_then(|v| v.as_bool());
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

    /// Flattens one stored row for a reader, using provider projections for tool results.
    ///
    /// # Invariant
    ///
    /// A tool result's body is the exact output stored in its wire item, because that
    /// is the projection the agent saw. An injected channel result keeps its canonical
    /// text unchanged and carries separate UI render metadata; older raw envelopes are
    /// recognized here without rewriting the stored row.
    pub(crate) fn parse_stored(index: i64, kind: &str, display: &str, wire: Option<&str>) -> Self {
        let mut row = Self::parse(index, kind, display);
        if row.kind == Kind::ToolResult.as_str() {
            row.text = wire
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    value
                        .get("output")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_default();
        } else if row.kind == Kind::Inject.as_str() && row.harness && row.render.is_none() {
            row.render = injected_tool_result(&row.text, &format!("row:{index}"));
        }
        row
    }
}

/// Rebuilds the UI rendering of a stored channel notice without changing its text.
///
/// # Invariant
///
/// A channel notice is a late `exec` result. Its envelope is recognized by the fields
/// every channel result carries, and the returned description uses the ordinary
/// XML result projection and verdict head.
pub(crate) fn injected_tool_result(text: &str, identity: &str) -> Option<ToolResultRender> {
    let (envelope, _) = text.split_once('\n').unwrap_or((text, ""));
    let value: serde_json::Value = serde_json::from_str(envelope).ok()?;
    if !["id", "time", "waited", "matched", "exit"]
        .iter()
        .all(|key| value.get(*key).is_some())
    {
        return None;
    }
    let projected = crate::tools::projected_result(&value)?;
    let id = value
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("channel");
    let ok = value
        .get("exit")
        .and_then(serde_json::Value::as_i64)
        .map_or(true, |code| code == 0);
    let elapsed_ms = value
        .get("time")
        .and_then(serde_json::Value::as_str)
        .and_then(|time| {
            if let Some(milliseconds) = time.strip_suffix("ms") {
                milliseconds.parse::<u64>().ok()
            } else {
                time.strip_suffix('s')
                    .and_then(|seconds| seconds.parse::<f64>().ok())
                    .map(|seconds| (seconds * 1000.0).round() as u64)
            }
        })
        .unwrap_or(0);
    Some(ToolResultRender {
        call_id: format!("channel:{id}:{identity}"),
        tool: "exec".to_string(),
        stream: protocol::ToolStream::Stdout,
        text: projected,
        head: crate::agent::result_head(ok, elapsed_ms),
    })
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

/// The attachments a stored `tool_result` row recorded, by path.
pub(crate) fn attachments_of(value: &serde_json::Value) -> Vec<MediaRef> {
    value
        .get("attachments")
        .and_then(|v| v.as_array())
        .map(|list| list.iter().filter_map(MediaRef::from_json).collect())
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
    step: u64,
    text: &str,
    summary: &str,
) -> Option<(Kind, serde_json::Value)> {
    match part {
        "output" => Some((
            Kind::Text,
            json!({"role": "assistant", "text": text, "interrupted": true,
                   "item_id": item_id, "turn": turn, "step": step}),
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
                       "item_id": item_id, "turn": turn, "step": step}),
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
/// built from you": a notice, an error, the prompt in force, a reasoning entry with
/// no encrypted blob, a provider item whose payload was stripped.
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

/// The stored row of a user message: its text, and the attachments it named.
fn user_row(
    expanded: &crate::meta::Expanded,
    render: Option<&ToolResultRender>,
) -> serde_json::Value {
    let text = if expanded.harness {
        crate::prompts::harness_unwrap(expanded.text.clone())
    } else {
        expanded.text.clone()
    };
    let mut row = json!({
        "role": "user",
        "text": text,
        "by": if expanded.harness { BY_HARNESS } else { BY_OPERATOR },
    });
    if !expanded.attachments.is_empty() {
        row["attachments"] = json!(
            expanded
                .attachments
                .iter()
                .map(|i| i.to_json())
                .collect::<Vec<_>>()
        );
    }
    if let Some(render) = render {
        row["render"] = json!(render);
    }
    row
}

/// A stored row a request can carry: `wire_item` gave it a wire form.
///
/// # Invariant
///
/// `index` counts published events, including harness audit rows. `wire_item`
/// returns `None` for notices, errors, unreplayable provider items and other
/// bookkeeping, so their `content` is `NULL`. The kind predicate also excludes
/// legacy error rows. The walk and mask tape end share this one set.
pub(crate) const SENDABLE_ROW: &str = "content IS NOT NULL AND kind <> 'error'";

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

fn display_content(value: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
    if value.get(WIRE_OUTPUT).is_none() {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut display = value.clone();
    if let Some(fields) = display.as_object_mut() {
        fields.remove(WIRE_OUTPUT);
    }
    std::borrow::Cow::Owned(display)
}

pub(crate) fn wire_item(kind: Kind, value: &serde_json::Value) -> Option<serde_json::Value> {
    let text_of = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    // Attachments stay in `display` and resolve per request.
    match kind {
        // Records a request reads, not messages it sends: `prompt`/`tool_set` rebuild the
        // wire head.
        Kind::System
        | Kind::Tools
        | Kind::Instructions
        | Kind::AgentsMd
        | Kind::PlanRow
        | Kind::Info => None,
        // Text and injection rows are user turns. Authorship decides whether
        // projection adds the harness marker.
        Kind::Text | Kind::Inject => {
            let role = text_of("role");
            let rendered = value
                .get("render")
                .and_then(|render| render.get("text"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            // The provider projection adds the harness marker by message type; display
            // text and the UI's tool-result body stay raw.
            let text = if role == "assistant" {
                text_of("text")
            } else {
                let harness = said_by_harness(kind, value) || rendered.is_some();
                harness_text(rendered.unwrap_or_else(|| text_of("text")), harness)
            };
            // Input messages spell text `input_text` (docs/notes/server-store.md).
            Some(if role == "assistant" {
                json!({"role": "assistant", "content": [{"type": "input_text", "text": text}]})
            } else {
                json!({"role": role, "content": text})
            })
        }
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
        Kind::ThinkingMark => Some(json!({"role": "user", "content": sent_text(kind, value)})),
        Kind::ToolResult => Some(json!({
            "type": "function_call_output",
            "call_id": text_of("call_id"),
            // Projection is provider-only; `display` keeps the original answer.
            "output": harness_text(
                value
                    .get(WIRE_OUTPUT)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| match value.get("output") {
                        Some(serde_json::Value::String(text)) => text.clone(),
                        Some(other) if !other.is_null() => other.to_string(),
                        _ => String::new(),
                    }),
                said_by_harness(kind, value),
            ),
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
        // Records the harness's own audit trail, never a message the model answers.
        Kind::Notice
        | Kind::Error
        | Kind::Command
        | Kind::CommandResult
        | Kind::LiveCompactRequest => None,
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
/// this line is what `get_trajectory` shows, and a blank one reads as "nothing
/// happened here". See `docs/notes/server-store.md`.
pub(crate) fn activity_brief(item: &serde_json::Value) -> String {
    let Some(kind) = item["type"].as_str() else {
        return "a provider tool ran (its item was not recorded)".to_string();
    };
    format!("{}{}", activity_name(kind), activity_detail(item))
}

// One shape for every reader: the scan, the store and the request all agree.
pub use crate::multimodal::MediaRef;

pub fn status_name(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Running => "running",
        SessionStatus::Wait => "wait",
        SessionStatus::Error => "error",
    }
}

fn parse_status(s: &str) -> SessionStatus {
    match s {
        "running" => SessionStatus::Running,
        "wait" => SessionStatus::Wait,
        "error" => SessionStatus::Error,
        _ => SessionStatus::Idle,
    }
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
