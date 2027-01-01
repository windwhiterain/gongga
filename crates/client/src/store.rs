//! The client's own database: the server's tables, filled by the server's deltas.
//!
//! See `docs/notes/client-store.md`.
//!
//! # Invariant
//!
//! This is not a cache of rendered rows. It is the server's state, in the server's
//! own schema -- the same `schema_tables.sql` the server executes -- so a row here
//! is the same row there, under the same primary key. Applying a delta twice is
//! therefore applying it once: `INSERT OR REPLACE` on that key is the whole of the
//! write path, and a replay cannot make the file longer.
//!
//! # Invariant
//!
//! The writer is [`Store::upsert_rows`], fed by rows queued as events arrive and
//! flushed once per runtime loop step in one transaction.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};
use rusqlite::{Connection, OptionalExtension, params};

/// One endpoint's copy under this client's root.
///
/// # Invariant
///
/// One endpoint is one state: another server's rows are another file, never a
/// second meaning for the same number. See `docs/notes/client-store.md`.
pub fn state_path(root: &Path, endpoint: &str) -> PathBuf {
    root.join(crate::frame::escaped(endpoint)).join("state.db")
}

/// Where the client home records the shape its copies were written in.
///
/// # Invariant
///
/// One home, one number: the copies under it are all of one shape, so a greeting
/// that states another is a reason to clear them all, never to keep two.
fn stamp_path(root: &Path) -> PathBuf {
    root.join(PROTOCOL_FILE)
}

/// What that file is called, beside the settings a window keeps.
const PROTOCOL_FILE: &str = "protocol";

/// The shape the copies under `root` were written in, if this home ever stated one.
pub fn stamped(root: &Path) -> Option<u32> {
    std::fs::read_to_string(stamp_path(root))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Records that the copies under `root` are now of `protocol`'s shape.
pub fn stamp(root: &Path, protocol: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(stamp_path(root), format!("{protocol}\n"))
}

/// Deletes every copy of server state under `root`, and nothing else.
///
/// # Invariant
///
/// Copies only: `client.toml` (the window's settings, the address and the key) and
/// `roster/` (the list a window drew) are this process's own records, not another
/// server's state, and outlive every copy. See `docs/notes/client-store.md`.
pub fn clear(root: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        for name in ["state.db", "state.db-wal", "state.db-shm"] {
            match std::fs::remove_file(dir.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Every table the server has, byte for byte: one schema, two databases.
const TABLES: &str = include_str!("../../server/src/schema_tables.sql");
/// The triggers that keep a stored row honest. A copy without them is a copy whose
/// rows may disagree with themselves.
const TRIGGERS: &str = include_str!("../../server/src/schema_triggers.sql");

/// One queued replica row, serialized once when the event arrives.
pub struct PendingRow {
    pub session: String,
    pub index: i64,
    pub kind: String,
    pub display: String,
    pub call_id: Option<String>,
    pub created_at: i64,
}

/// One client's copy of one server's state.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (or creates) the copy at `path`, with the server's schema.
    ///
    /// # Invariant
    ///
    /// The tables are created only in a file that has none, and never repaired: two
    /// schemas that differ have no "same row" to share. Which shape a copy is of is
    /// the home's stamp, compared at every greeting; a copy of another shape is
    /// deleted and written again there, never reshaped here.
    /// See `docs/notes/client-store.md`.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        // A copy is written by one process and read by one process; a second writer
        // would be a second owner of the same rows.
        conn.pragma_update(None, "journal_mode", "WAL")
            .context("setting the journal mode")?;
        // A transcript may precede its session row. Tables and keys are the server's; enforcement waits for that row.
        conn.pragma_update(None, "foreign_keys", false)
            .context("setting foreign keys")?;
        conn.execute_batch(&format!("{TABLES}\n{TRIGGERS}"))
            .context("creating the tables the server has")?;
        Ok(Self { conn })
    }

    /// Writes a batch of transcript rows in one SQLite transaction.
    ///
    /// # Invariant
    ///
    /// Triggers forbid deleting or updating a non-tail row: a missing row is inserted
    /// directly, only the maximum-index tail row is replaced, and an existing non-tail
    /// row is left alone. All rows commit in one transaction and errors reach the caller.
    pub fn upsert_rows(&self, rows: &[PendingRow]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut ids: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
            let mut session_id = tx.prepare("SELECT id FROM sessions WHERE name = ?1")?;
            let mut max_index =
                tx.prepare("SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1")?;
            let mut row_exists = tx.prepare(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id = ?1 AND [index] = ?2)",
            )?;
            let mut delete_tail = tx.prepare(
                "DELETE FROM messages WHERE session_id = ?1 AND [index] = ?2 \
                 AND [index] = (SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1)",
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO messages
                     (session_id, [index], kind, content, display, call_id, turn, step, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?5, NULL, NULL, ?6)",
            )?;
            for row in rows {
                let id = match ids.get(row.session.as_str()).copied() {
                    Some(id) => id,
                    None => {
                        let found = session_id
                            .query_row(params![row.session.as_str()], |r| r.get::<_, i64>(0))
                            .optional()?;
                        let Some(id) = found else {
                            continue;
                        };
                        ids.insert(row.session.as_str(), id);
                        id
                    }
                };
                let exists: bool = row_exists.query_row(params![id, row.index], |r| r.get(0))?;
                if exists {
                    let max: i64 = max_index.query_row(params![id], |r| r.get(0))?;
                    if max != row.index {
                        continue;
                    }
                    delete_tail.execute(params![id, row.index])?;
                }
                insert.execute(params![
                    id,
                    row.index,
                    row.kind.as_str(),
                    row.display.as_str(),
                    row.call_id.as_deref(),
                    row.created_at
                ])?;
            }
        }
        tx.commit()
    }

    /// Forgets a session's rows: the server no longer has the session.
    ///
    /// # Invariant
    ///
    /// The append-only trigger permits cutting only the current maximum index, so
    /// a whole-session removal deletes in descending index order inside one
    /// transaction; a single ascending `DELETE` aborts on its first row.
    pub fn remove_session(&self, session: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        Self::delete_messages_tx(&tx, session)?;
        tx.commit()
    }

    fn delete_messages_tx(conn: &Connection, session: i64) -> rusqlite::Result<()> {
        let indices: Vec<i64> = {
            let mut query = conn.prepare(
                "SELECT [index] FROM messages WHERE session_id = ?1 ORDER BY [index] DESC",
            )?;
            let rows = query.query_map(params![session], |r| r.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut delete =
            conn.prepare("DELETE FROM messages WHERE session_id = ?1 AND [index] = ?2")?;
        for index in indices {
            delete.execute(params![session, index])?;
        }
        Ok(())
    }

    /// The row a name stands for: its id and when it was created.
    ///
    /// # Invariant
    ///
    /// A name is the server's, and it is unique in its table, so this is a lookup and
    /// not a decision. Nothing here invents an id for a name the copy does not hold.
    pub fn session_by_name(&self, name: &str) -> Option<(i64, i64)> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, created_at FROM sessions WHERE name = ?1")
            .ok()?;
        let mut rows = statement.query(rusqlite::params![name]).ok()?;
        let row = rows.next().ok()??;
        Some((row.get(0).ok()?, row.get(1).ok()?))
    }

    /// Write the server's session row, making the window's session a query, not a map. See `docs/notes/client-store.md`.
    /// # Invariant
    ///
    /// Only the columns the server publishes are written. `session_key` is the server's
    /// own affinity key and is not on the wire, so the copy leaves it empty rather than
    /// inventing one: a column this copy cannot state is a column nobody reads here.
    pub fn upsert_session(&self, row: &crate::protocol::SessionInfo) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        Self::upsert_session_tx(&tx, row)?;
        tx.commit()
    }

    /// Writes the greeting's whole session list in one transaction.
    pub fn upsert_sessions(&self, rows: &[crate::protocol::SessionInfo]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        for row in rows {
            Self::upsert_session_tx(&tx, row)?;
        }
        tx.commit()
    }

    fn upsert_session_tx(
        conn: &Connection,
        row: &crate::protocol::SessionInfo,
    ) -> rusqlite::Result<()> {
        // A stale id must not keep this name, or `session_by_name` mis-maps new rows.
        let stale: Vec<i64> = {
            let mut query = conn.prepare("SELECT id FROM sessions WHERE name = ?1 AND id != ?2")?;
            let rows = query.query_map(params![row.name, row.id], |r| r.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for old_id in stale {
            Self::delete_messages_tx(conn, old_id)?;
            conn.execute("DELETE FROM sessions WHERE id = ?1", params![old_id])?;
        }
        conn.prepare_cached(
            "INSERT INTO sessions (id, session_key, name, status, model, cwd, created_at, updated_at) \
             VALUES (?1, '', ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(id) DO UPDATE SET name = ?2, status = ?3, model = ?4, cwd = ?5, \
             updated_at = ?7",
        )?
        .execute(rusqlite::params![
            row.id,
            row.name,
            format!("{:?}", row.status).to_lowercase(),
            row.model.clone().unwrap_or_default(),
            row.cwd,
            row.created_at,
            row.updated_at,
        ])?;
        Ok(())
    }

    /// The newest row number this copy holds for `session`, or 0 for none.
    ///
    /// # Invariant
    ///
    /// The copy's own position, read from the rows themselves: a stamp kept beside
    /// them could disagree with what is stored, and this is the number a greeting is
    /// compared against.
    pub fn newest(&self, session: i64) -> anyhow::Result<i64> {
        let mut statement = self.conn.prepare_cached(
            "SELECT COALESCE(MAX([index]), 0) FROM messages WHERE session_id = ?1",
        )?;
        let newest: i64 = statement
            .query_row(rusqlite::params![session], |row| row.get(0))
            .map_err(|e| anyhow!("reading a transcript's end: {e}"))?;
        Ok(newest)
    }
}
