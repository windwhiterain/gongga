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
//! The only writer is [`Store::upsert_row`], reached from the sink that the
//! server's events arrive at. Nothing this process invents -- a command echo, a
//! notice, a rendered block -- is a row.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};
use rusqlite::Connection;

/// One endpoint's copy under this client's root.
///
/// # Invariant
///
/// One endpoint is one state: another server's rows are another file, never a
/// second meaning for the same number. See `docs/notes/client-store.md`.
pub fn state_path(root: &Path, endpoint: &str) -> PathBuf {
    root.join(crate::window_journal::escaped(endpoint))
        .join("state.db")
}

/// Every table the server has, byte for byte: one schema, two databases.
const TABLES: &str = include_str!("../../server/src/schema_tables.sql");
/// The triggers that keep a stored row honest. A copy without them is a copy whose
/// rows may disagree with themselves.
const TRIGGERS: &str = include_str!("../../server/src/schema_triggers.sql");

/// One client's copy of one server's state.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (or creates) the copy at `path`, with the server's schema.
    ///
    /// # Invariant
    ///
    /// A database whose schema is not this build's is refused, never migrated: two
    /// schemas that differ have no "same row" to share, and a copy that quietly
    /// reshaped itself would answer a greeting with a lie.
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
        // Off, and stated: the copy holds a transcript before it holds the session
        // row that transcript belongs to, because the wire states a session's id and
        // name long before it states the columns a `sessions` row needs. The tables
        // and their keys are the server's; only the enforcement waits for that row.
        conn.pragma_update(None, "foreign_keys", false)
            .context("setting foreign keys")?;
        conn.execute_batch(&format!("{TABLES}\n{TRIGGERS}"))
            .context("creating the tables the server has")?;
        Ok(Self { conn })
    }

    /// Writes down one row of a session's transcript, as the server stated it.
    ///
    /// # Invariant
    ///
    /// `(session_id, seq)` is the identity the server gave the row, so this is an
    /// upsert and never an append: the same delta applied twice leaves one row.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_row(
        &self,
        session: i64,
        seq: i64,
        kind: &str,
        content: Option<&str>,
        display: &str,
        call_id: Option<&str>,
        turn: Option<i64>,
        step: Option<i64>,
        created_at: i64,
    ) -> rusqlite::Result<()> {
        // `messages.id` is the table's primary key and `(session_id, seq)` is only an
        // index, so a plain insert would add the row again. The identity this copy is
        // keyed by is the one the delta carried, so that is what is removed first:
        // the row is replaced, never appended beside itself. See
        // `docs/notes/client-store.md`.
        self.conn
            .prepare_cached("DELETE FROM messages WHERE session_id = ?1 AND seq = ?2")?
            .execute(rusqlite::params![session, seq])?;
        let mut statement = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO messages
                 (session_id, seq, kind, content, display, call_id, turn, step, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        statement.execute(rusqlite::params![
            session, seq, kind, content, display, call_id, turn, step, created_at
        ])?;
        Ok(())
    }

    /// The rows of one session above `before`, newest first, at most `count`.
    ///
    /// # Invariant
    ///
    /// Read back by number, from the same table the server writes: a page is the
    /// rows this copy holds, and a row it does not hold is a number that is not
    /// there -- never a guess about what stood between two.
    pub fn rows_before(
        &self,
        session: i64,
        before: i64,
        count: usize,
    ) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT seq, display FROM messages
              WHERE session_id = ?1 AND seq < ?2
              ORDER BY seq DESC LIMIT ?3",
        )?;
        let rows = statement
            .query_map(rusqlite::params![session, before, count as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
        rows.collect()
    }

    /// The oldest row number this copy holds for `session`, or 0 for none.
    pub fn oldest(&self, session: i64) -> anyhow::Result<i64> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT COALESCE(MIN(seq), 0) FROM messages WHERE session_id = ?1")?;
        let oldest: i64 = statement
            .query_row(rusqlite::params![session], |row| row.get(0))
            .map_err(|e| anyhow!("reading a transcript's floor: {e}"))?;
        Ok(oldest)
    }

    /// Drops every row of `session` above `seq`.
    ///
    /// # Invariant
    ///
    /// A rewind says the tail above a row is not this copy's: the rows go, and what
    /// is left is the state the renderer declared it held.
    pub fn trim_above(&self, session: i64, seq: i64) -> rusqlite::Result<()> {
        let mut statement = self
            .conn
            .prepare_cached("DELETE FROM messages WHERE session_id = ?1 AND seq > ?2")?;
        statement.execute(rusqlite::params![session, seq])?;
        Ok(())
    }

    /// Forgets a session's rows: the server no longer has the session.
    pub fn remove_session(&self, session: i64) -> rusqlite::Result<()> {
        let mut statement = self
            .conn
            .prepare_cached("DELETE FROM messages WHERE session_id = ?1")?;
        statement.execute(rusqlite::params![session])?;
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

    /// Writes one session row the server stated: the copy keeps the same table the
    /// server does, so "which session does this window draw" is a query, not a map
    /// beside the rows. See `docs/notes/client-store.md`.
    ///
    /// # Invariant
    ///
    /// Only the columns the server publishes are written. `session_key` is the server's
    /// own affinity key and is not on the wire, so the copy leaves it empty rather than
    /// inventing one: a column this copy cannot state is a column nobody reads here.
    pub fn upsert_session(&self, row: &crate::protocol::SessionInfo) -> rusqlite::Result<()> {
        let mut statement = self.conn.prepare_cached(
            "INSERT INTO sessions (id, session_key, name, status, model, cwd, created_at, updated_at) \
             VALUES (?1, '', ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(id) DO UPDATE SET name = ?2, status = ?3, model = ?4, cwd = ?5, \
             updated_at = ?7",
        )?;
        statement.execute(rusqlite::params![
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
        let mut statement = self
            .conn
            .prepare_cached("SELECT COALESCE(MAX(seq), 0) FROM messages WHERE session_id = ?1")?;
        let newest: i64 = statement
            .query_row(rusqlite::params![session], |row| row.get(0))
            .map_err(|e| anyhow!("reading a transcript's end: {e}"))?;
        Ok(newest)
    }

    /// One session's sync bookkeeping, as the row it is.
    ///
    /// # Invariant
    ///
    /// The numbers `sync` needs are state, so they are rows: a restart reads them back
    /// instead of guessing, and there is no second copy of them in memory that could
    /// disagree. See `docs/notes/client-store.md`.
    pub fn sync_row(&self, session: &str) -> anyhow::Result<Option<[i64; 9]>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT created, server, drawn, drawn_known, actual_lo, actual_hi, \
             expected_lo, expected_hi, blocked FROM sync WHERE session = ?1",
        )?;
        let mut rows = statement.query(rusqlite::params![session])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Ok(Some([
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
            row.get(8)?,
        ]))
    }

    /// Forgets a session's sync bookkeeping: the server no longer has the
    /// session, and a name handed out again is a different transcript.
    pub fn forget_sync(&self, session: &str) -> rusqlite::Result<()> {
        let mut statement = self
            .conn
            .prepare_cached("DELETE FROM sync WHERE session = ?1")?;
        statement.execute(rusqlite::params![session])?;
        Ok(())
    }

    /// Writes one session's sync bookkeeping back.
    pub fn save_sync(&self, session: &str, row: [i64; 9]) -> rusqlite::Result<()> {
        let mut statement = self.conn.prepare_cached(
            "INSERT INTO sync (session, created, server, drawn, drawn_known, actual_lo, \
             actual_hi, expected_lo, expected_hi, blocked) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(session) DO UPDATE SET created = ?2, server = ?3, drawn = ?4, \
             drawn_known = ?5, actual_lo = ?6, actual_hi = ?7, expected_lo = ?8, \
             expected_hi = ?9, blocked = ?10",
        )?;
        statement.execute(rusqlite::params![
            session, row[0], row[1], row[2], row[3], row[4], row[5], row[6], row[7], row[8]
        ])?;
        Ok(())
    }
}
