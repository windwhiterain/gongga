//! Memory checkpoints and their visibility views.
//! See `SPEC.md` "Memory Mask".

use anyhow::{Context, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::store::Kind;

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;

const MASK: &str = "mask";
const UNMASK: &str = "unmask";
const RECALL_CAUSE: &str = "recall";
/// The cause a capacity refusal writes: the provider's own refusal shrank the view.
pub(crate) const REFUSAL_CAUSE: &str = "refusal";
/// How many successful requests raise the visible limit one step.
const SUCCESS_STREAK_TO_GROW: i64 = 3;

/// A committed memory checkpoint. The source range is `(source_after_seq, cutoff_seq]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memorized {
    pub id: String,
    pub output: String,
    pub checkpoint_id: i64,
    pub source_after_seq: i64,
    pub cutoff_seq: i64,
    pub result_seq: i64,
    pub view_generation: u64,
}

/// What a `memorize` call did: committed a checkpoint, or explained why not.
///
/// # Invariant
///
/// `Nothing` is successful and writes no row, matching live compaction's contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemorizeCommit {
    Checkpointed(Memorized),
    Nothing(String),
}

/// The visibility changes and tool-result position committed by one `recall` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecall {
    pub output: String,
    pub result_seq: i64,
    pub recalled: Vec<String>,
    pub auto_masked: Vec<String>,
    pub view_generation: u64,
}

/// The visibility changes committed by enforcing a configured unmasked-block count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitEnforced {
    pub auto_masked: Vec<String>,
    pub view_generation: u64,
}

/// What one capacity refusal did to the session's adaptive visible limit.
///
/// # Invariant
///
/// `lowered` is false only when the limit already sits at the ordinary tail, which
/// masking cannot remove. A turn reads that as a refusal no smaller view can answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalEnforced {
    pub limit: u64,
    pub lowered: bool,
    pub auto_masked: Vec<String>,
    pub view_generation: u64,
}

/// The limit one refusal asks for: half of it, never through the floor.
pub(crate) fn halved_limit(limit: i64, floor: i64) -> i64 {
    (limit / 2).max(floor).max(1)
}

/// The limit one success streak restores: half again as much, never past the ceiling.
pub(crate) fn grown_limit(limit: i64, ceiling: i64) -> i64 {
    limit
        .saturating_mul(3)
        .div_euclid(2)
        .min(ceiling)
        .max(limit)
}

/// The stable public identifier of a memory checkpoint.
pub fn public_id(session_id: i64, checkpoint_id: i64) -> String {
    format!("mem:{session_id}:{checkpoint_id}")
}

/// Adds memory masks after live compaction has created its checkpoint tables.
pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    if conn
        .prepare("SELECT kind FROM live_compact_checkpoints LIMIT 1")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE live_compact_checkpoints
             ADD COLUMN kind TEXT NOT NULL DEFAULT 'cut'",
            [],
        )?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_state (
            session_id          INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            view_generation     INTEGER NOT NULL DEFAULT 0 CHECK (view_generation >= 0),
            next_unmasked_order INTEGER NOT NULL DEFAULT 0 CHECK (next_unmasked_order >= 0),
            unmasked_count      INTEGER NOT NULL DEFAULT 0 CHECK (unmasked_count >= 0),
            unmasked_tokens     INTEGER CHECK (unmasked_tokens IS NULL OR unmasked_tokens >= 0),
            unmasked_ctx_limit  INTEGER CHECK (unmasked_ctx_limit IS NULL OR unmasked_ctx_limit >= 0),
            unmasked_ctx_streak INTEGER NOT NULL DEFAULT 0 CHECK (unmasked_ctx_streak >= 0)
        );

        CREATE TABLE IF NOT EXISTS memory_blocks (
            checkpoint_id   INTEGER PRIMARY KEY REFERENCES live_compact_checkpoints(id) ON DELETE CASCADE,
            session_id      INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            source_after_seq INTEGER NOT NULL,
            cutoff_seq      INTEGER NOT NULL,
            summary         TEXT NOT NULL,
            token_count     INTEGER CHECK (token_count IS NULL OR token_count >= 0),
            unmasked_order  INTEGER,
            created_at      INTEGER NOT NULL,
            CHECK (unmasked_order IS NULL OR unmasked_order >= 0)
        );
        CREATE INDEX IF NOT EXISTS memory_blocks_by_session
            ON memory_blocks(session_id, checkpoint_id);
        CREATE UNIQUE INDEX IF NOT EXISTS memory_blocks_unmasked_fifo
            ON memory_blocks(session_id, unmasked_order)
            WHERE unmasked_order IS NOT NULL;

        CREATE TABLE IF NOT EXISTS memory_view_events (
            id            INTEGER PRIMARY KEY,
            session_id    INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            checkpoint_id INTEGER NOT NULL REFERENCES memory_blocks(checkpoint_id) ON DELETE CASCADE,
            action        TEXT NOT NULL CHECK (action IN ('mask', 'unmask')),
            cause         TEXT NOT NULL,
            generation    INTEGER NOT NULL CHECK (generation >= 0),
            created_at    INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS memory_view_events_by_session
            ON memory_view_events(session_id, id);
        CREATE INDEX IF NOT EXISTS memory_view_events_by_checkpoint
            ON memory_view_events(checkpoint_id, id);

        CREATE TRIGGER IF NOT EXISTS memory_blocks_count_insert
        AFTER INSERT ON memory_blocks
        WHEN NEW.unmasked_order IS NOT NULL
        BEGIN
            UPDATE memory_state
               SET unmasked_count = unmasked_count + 1
             WHERE session_id = NEW.session_id;
        END;
        CREATE TRIGGER IF NOT EXISTS memory_blocks_count_delete
        AFTER DELETE ON memory_blocks
        WHEN OLD.unmasked_order IS NOT NULL
        BEGIN
            UPDATE memory_state
               SET unmasked_count = unmasked_count - 1
             WHERE session_id = OLD.session_id;
        END;
        CREATE TRIGGER IF NOT EXISTS memory_blocks_count_mask
        AFTER UPDATE OF unmasked_order ON memory_blocks
        WHEN OLD.unmasked_order IS NOT NULL AND NEW.unmasked_order IS NULL
        BEGIN
            UPDATE memory_state
               SET unmasked_count = unmasked_count - 1
             WHERE session_id = OLD.session_id;
        END;
        CREATE TRIGGER IF NOT EXISTS memory_blocks_count_unmask
        AFTER UPDATE OF unmasked_order ON memory_blocks
        WHEN OLD.unmasked_order IS NULL AND NEW.unmasked_order IS NOT NULL
        BEGIN
            UPDATE memory_state
               SET unmasked_count = unmasked_count + 1
             WHERE session_id = NEW.session_id;
        END;",
    )?;
    if conn
        .prepare("SELECT token_count FROM memory_blocks LIMIT 1")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE memory_blocks ADD COLUMN token_count INTEGER",
            [],
        )?;
    }
    if conn
        .prepare("SELECT unmasked_tokens FROM memory_state LIMIT 1")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE memory_state ADD COLUMN unmasked_tokens INTEGER",
            [],
        )?;
    }
    if conn
        .prepare("SELECT unmasked_ctx_limit FROM memory_state LIMIT 1")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE memory_state ADD COLUMN unmasked_ctx_limit INTEGER",
            [],
        )?;
    }
    if conn
        .prepare("SELECT unmasked_ctx_streak FROM memory_state LIMIT 1")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE memory_state ADD COLUMN unmasked_ctx_streak INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS file_ranges (
            range_id      INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id    INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            machine       TEXT NOT NULL,
            path          TEXT NOT NULL,
            start_line    INTEGER NOT NULL,
            end_line      INTEGER NOT NULL,
            base_content  TEXT NOT NULL,
            base_seq      INTEGER NOT NULL,
            latest_seq    INTEGER NOT NULL,
            visible_order INTEGER,
            token_count   INTEGER,
            updated_at    INTEGER NOT NULL,
            UNIQUE(session_id, machine, path, start_line, end_line)
        );
        CREATE TABLE IF NOT EXISTS file_reads (
            session_id  INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            seq         INTEGER NOT NULL,
            range_id    INTEGER NOT NULL REFERENCES file_ranges(range_id) ON DELETE CASCADE,
            token_count INTEGER,
            PRIMARY KEY (session_id, seq)
        );
        CREATE TABLE IF NOT EXISTS call_memories (
            memory_id     INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id    INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            call_key      INTEGER NOT NULL,
            call_seq      INTEGER NOT NULL,
            visible_order INTEGER,
            token_count   INTEGER,
            updated_at    INTEGER NOT NULL,
            UNIQUE(session_id, call_seq)
        );
        CREATE INDEX IF NOT EXISTS call_memories_by_key
            ON call_memories(session_id, call_key);
        CREATE TABLE IF NOT EXISTS call_memory_rows (
            session_id  INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            seq         INTEGER NOT NULL,
            memory_id   INTEGER NOT NULL REFERENCES call_memories(memory_id) ON DELETE CASCADE,
            token_count INTEGER,
            PRIMARY KEY (session_id, seq)
        );",
    )?;
    Ok(())
}

#[derive(Debug)]
pub(crate) struct StoredCall {
    pub(crate) seq: i64,
    pub(crate) turn: Option<i64>,
    pub(crate) step: Option<i64>,
    pub(crate) arguments: Value,
}

#[derive(Debug, Clone, Copy)]
struct State {
    view_generation: i64,
    next_unmasked_order: i64,
    unmasked_count: i64,
}

#[derive(Debug)]
struct RequestedBlock {
    checkpoint_id: i64,
    id: String,
    unmasked: bool,
    tokens: Option<i64>,
}

pub(crate) fn stored_call(
    conn: &Connection,
    session_id: i64,
    call_id: &str,
    expected_tool: &str,
) -> anyhow::Result<StoredCall> {
    let (seq, display, turn, step) = conn.query_row(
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
    let display: Value = serde_json::from_str(&display)
        .with_context(|| format!("could not read tool call {call_id}"))?;
    let arguments = unwrap_call(display, call_id, expected_tool)?;
    Ok(StoredCall {
        seq,
        turn,
        step,
        arguments,
    })
}

/// The effective arguments of a stored call, read through the `gongga_cli` envelope.
///
/// # Invariant
///
/// SPEC: `<tool>(**args) == gongga_cli(Cmd{name: <tool>})`. A call naming
/// `expected` in `cmd` is `expected`'s call, its arguments `cmd.args`. The loop
/// stores the call as the model spelled it; the command reads the envelope here.
pub(crate) fn unwrap_call(display: Value, call_id: &str, expected: &str) -> anyhow::Result<Value> {
    let name = display
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let arguments = display
        .get("arguments")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("call {call_id} has no encoded arguments"))?;
    let arguments: Value = serde_json::from_str(arguments)
        .with_context(|| format!("could not read arguments of call {call_id}"))?;
    let (name, arguments) = if name == "gongga_cli" {
        let cmd = arguments.get("cmd").cloned().unwrap_or(Value::Null);
        let inner = cmd
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let args = cmd
            .get("args")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        (inner, args)
    } else {
        (name, arguments)
    };
    if name != expected {
        bail!("call {call_id} is not a {expected} call");
    }
    Ok(arguments)
}

fn checkpoint_from_public_id(session_id: i64, id: &str) -> anyhow::Result<i64> {
    let mut parts = id.split(':');
    let (Some("mem"), Some(session), Some(checkpoint), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("invalid memory id {id:?}");
    };
    let stated_session = session
        .parse::<i64>()
        .with_context(|| format!("invalid memory id {id:?}"))?;
    if stated_session != session_id {
        bail!("memory id {id:?} does not belong to session {session_id}");
    }
    let checkpoint_id = checkpoint
        .parse::<i64>()
        .with_context(|| format!("invalid memory id {id:?}"))?;
    if public_id(session_id, checkpoint_id) != id {
        bail!("memory id {id:?} is not in canonical mem:<session>:<checkpoint> form");
    }
    Ok(checkpoint_id)
}

fn ensure_state(conn: &Connection, session_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO memory_state (session_id) VALUES (?1)
         ON CONFLICT(session_id) DO NOTHING",
        params![session_id],
    )?;
    Ok(())
}

fn read_state(conn: &Connection, session_id: i64) -> rusqlite::Result<State> {
    conn.query_row(
        "SELECT view_generation, next_unmasked_order, unmasked_count
         FROM memory_state WHERE session_id = ?1",
        params![session_id],
        |row| {
            Ok(State {
                view_generation: row.get(0)?,
                next_unmasked_order: row.get(1)?,
                unmasked_count: row.get(2)?,
            })
        },
    )
}

fn nonnegative(value: i64, what: &str) -> anyhow::Result<u64> {
    u64::try_from(value).map_err(|_| anyhow!("{what} is negative: {value}"))
}

fn advance_generation(conn: &Connection, session_id: i64) -> anyhow::Result<i64> {
    let current = read_state(conn, session_id)?.view_generation;
    let next = current
        .checked_add(1)
        .ok_or_else(|| anyhow!("memory view generation overflow for session {session_id}"))?;
    conn.execute(
        "UPDATE memory_state SET view_generation = ?2 WHERE session_id = ?1",
        params![session_id, next],
    )?;
    Ok(next)
}

fn record_view_event(
    conn: &Connection,
    session_id: i64,
    checkpoint_id: i64,
    action: &str,
    cause: &str,
    generation: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO memory_view_events
         (session_id, checkpoint_id, action, cause, generation, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            session_id,
            checkpoint_id,
            action,
            cause,
            generation,
            crate::store::now_millis()
        ],
    )?;
    Ok(())
}

fn maximum(value: u64) -> anyhow::Result<i64> {
    i64::try_from(value).map_err(|_| anyhow!("max_unmasked_blocks exceeds SQLite integer range"))
}

fn projected_unmasked_tokens(conn: &Connection, session_id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT unmasked_tokens FROM memory_state WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )
}

/// The session's stored adaptive limit and its success streak.
fn stored_limit(conn: &Connection, session_id: i64) -> rusqlite::Result<(Option<i64>, i64)> {
    conn.query_row(
        "SELECT unmasked_ctx_limit, unmasked_ctx_streak FROM memory_state WHERE session_id = ?1",
        params![session_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

/// Masks the FIFO head of the unmasked set, reporting the id and tokens it removed.
///
/// # Invariant
///
/// One implementation serves every eviction cause; the head lookup uses the partial
/// FIFO index, and a head that changed under the update is an error, never a retry.
fn mask_fifo_head(
    conn: &Connection,
    session_id: i64,
    cause: &str,
    generation: i64,
) -> anyhow::Result<Option<(String, Option<i64>)>> {
    let head = conn
        .query_row(
            "SELECT checkpoint_id, token_count FROM memory_blocks
             WHERE session_id = ?1 AND unmasked_order IS NOT NULL
             ORDER BY unmasked_order ASC LIMIT 1",
            params![session_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .optional()?;
    let Some((checkpoint_id, tokens)) = head else {
        return Ok(None);
    };
    let changed = conn.execute(
        "UPDATE memory_blocks SET unmasked_order = NULL
         WHERE session_id = ?1 AND checkpoint_id = ?2 AND unmasked_order IS NOT NULL",
        params![session_id, checkpoint_id],
    )?;
    if changed != 1 {
        bail!("memory FIFO head changed while enforcing session {session_id}'s limit");
    }
    record_view_event(conn, session_id, checkpoint_id, MASK, cause, generation)?;
    Ok(Some((public_id(session_id, checkpoint_id), tokens)))
}

/// Masks the FIFO head until the configured count holds, at one pinned generation.
///
/// # Invariant
///
/// The count is maintained by triggers and every head lookup uses the partial FIFO index.
fn enforce_limit_at_generation(
    conn: &Connection,
    session_id: i64,
    maximum_tokens: Option<i64>,
    mut unmasked_tokens: Option<i64>,
    cause: &str,
    generation: i64,
) -> anyhow::Result<Vec<String>> {
    let mut auto_masked = Vec::new();
    while maximum_tokens.is_some_and(|limit| unmasked_tokens.unwrap_or(0) > limit) {
        if read_state(conn, session_id)?.unmasked_count == 0 {
            break;
        }
        let head = mask_fifo_head(conn, session_id, cause, generation)?;
        let Some((id, tokens)) = head else {
            bail!("memory unmasked count has no corresponding FIFO head for session {session_id}");
        };
        auto_masked.push(id);
        match (unmasked_tokens.as_mut(), tokens) {
            (Some(visible), Some(tokens)) => *visible = visible.saturating_sub(tokens).max(0),
            // Unmeasured block: the next request's count is the only honest answer.
            _ => {
                unmasked_tokens = None;
                break;
            }
        }
    }
    if maximum_tokens.is_some() {
        conn.execute(
            "UPDATE memory_state SET unmasked_tokens = ?2 WHERE session_id = ?1",
            params![session_id, unmasked_tokens],
        )?;
    }
    Ok(auto_masked)
}

impl crate::store::Store {
    /// Commits a mask checkpoint, its visible summary artifact, and its memory block.
    ///
    /// # Invariant
    ///
    /// The transcript is append-only and the view does not change here: the block joins the
    /// unmasked queue, and only the visible ceiling masks a block.
    pub fn memorize(
        &self,
        session_id: i64,
        call_id: &str,
        content: &Value,
    ) -> anyhow::Result<MemorizeCommit> {
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        let call = stored_call(
            &tx,
            session_id,
            call_id,
            crate::tools::memory::MEMORIZE_TOOL,
        )?;
        let summary = call
            .arguments
            .get("summary")
            .and_then(Value::as_str)
            .filter(|summary| !summary.trim().is_empty())
            .ok_or_else(|| anyhow!("memorize requires a non-empty summary"))?;

        let bounds = crate::live_compact::bounds(&tx, session_id)?;
        let Some(segment_after_seq) = bounds.segment_after else {
            return Ok(MemorizeCommit::Nothing(
                "No compaction checkpoint has been opened for this session: nothing was \
                 memorized, and the history and memory view are untouched."
                    .to_string(),
            ));
        };
        let Some(round) = crate::live_compact::ordinary_round(&tx, session_id, segment_after_seq)?
        else {
            return Ok(MemorizeCommit::Nothing(
                "No completed tool round since the last checkpoint: nothing was memorized, \
                 and the history and memory view are untouched. Ask again once a step's calls \
                 have all returned."
                    .to_string(),
            ));
        };
        let requested: Option<i64> = tx.query_row(
            "SELECT MAX(seq) FROM messages
             WHERE session_id = ?1 AND kind = ?2 AND seq > ?3",
            params![
                session_id,
                crate::live_compact::REQUEST_KIND,
                bounds.last_result_seq.unwrap_or(0)
            ],
            |row| row.get(0),
        )?;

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
                call.seq,
                call.turn,
                call.step
            ],
            |row| row.get::<_, i64>(0),
        )?;
        let mut artifacts = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        artifacts.push(call.seq);

        ensure_state(&tx, session_id)?;
        tx.execute(
            "UPDATE memory_state SET unmasked_tokens = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        // The id needs the checkpoint row. Its result_seq placeholder is transaction-local.
        tx.execute(
            "INSERT INTO live_compact_checkpoints
             (session_id, segment_after_seq, request_seq, round_start_seq,
              cutoff_seq, result_seq, created_at, kind)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, 'mask')",
            params![
                session_id,
                segment_after_seq,
                requested.unwrap_or(call.seq),
                round.start_seq,
                round.cutoff_seq,
                crate::store::now_millis()
            ],
        )?;
        let checkpoint_id = tx.last_insert_rowid();
        let next_order = read_state(&tx, session_id)?.next_unmasked_order;
        tx.execute(
            "INSERT INTO memory_blocks
             (checkpoint_id, session_id, source_after_seq, cutoff_seq,
              summary, unmasked_order, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                checkpoint_id,
                session_id,
                segment_after_seq,
                round.cutoff_seq,
                summary,
                next_order,
                crate::store::now_millis()
            ],
        )?;
        tx.execute(
            "UPDATE memory_state SET next_unmasked_order = ?2 WHERE session_id = ?1",
            params![session_id, next_order.saturating_add(1)],
        )?;
        let view_generation = nonnegative(
            read_state(&tx, session_id)?.view_generation,
            "memory view generation",
        )?;
        let start_seq = segment_after_seq
            .checked_add(1)
            .ok_or_else(|| anyhow!("memory source range overflow"))?;
        let output = serde_json::json!({
            "id": public_id(session_id, checkpoint_id),
            "source_range": format!("{start_seq}:{}", round.cutoff_seq),
            "view_generation": view_generation,
        })
        .to_string();
        let mut result = content.clone();
        result["output"] = Value::String(output.clone());
        let result_seq = Self::append_message_conn(&tx, session_id, Kind::ToolResult, &result)?;
        tx.execute(
            "UPDATE live_compact_checkpoints SET result_seq = ?2 WHERE id = ?1",
            params![checkpoint_id, result_seq],
        )?;
        artifacts.push(result_seq);
        for message_seq in artifacts {
            tx.execute(
                "INSERT INTO live_compact_artifacts (session_id, message_seq, checkpoint_id)
                 VALUES (?1, ?2, ?3)",
                params![session_id, message_seq, checkpoint_id],
            )?;
        }
        tx.execute(
            "UPDATE sessions SET live_compact_baseline_tokens = NULL,
                    live_compact_interval_effective = NULL
             WHERE id = ?1",
            params![session_id],
        )?;
        tx.commit()?;
        Ok(MemorizeCommit::Checkpointed(Memorized {
            id: public_id(session_id, checkpoint_id),
            output,
            checkpoint_id,
            source_after_seq: segment_after_seq,
            cutoff_seq: round.cutoff_seq,
            result_seq,
            view_generation,
        }))
    }

    /// Commits one recall, including FIFO displacement and its tool result, atomically.
    ///
    /// # Invariant
    ///
    /// Every id is validated before the view changes. Each recalled block moves to the tail
    /// of the unmasked queue, so a block read again is not the next one evicted; duplicate
    /// ids still have no additional effect beyond that one move.
    pub fn recall(
        &self,
        session_id: i64,
        call_id: &str,
        content: &Value,
        max_unmasked_tokens: Option<u64>,
    ) -> anyhow::Result<MemoryRecall> {
        let maximum_tokens = max_unmasked_tokens
            .map(|value| crate::memory::maximum(value))
            .transpose()?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        let call = stored_call(&tx, session_id, call_id, crate::tools::memory::RECALL_TOOL)?;
        let ids = call
            .arguments
            .get("ids")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("recall requires an ids array"))?;
        if ids.is_empty() {
            bail!("recall requires at least one memory id");
        }
        let mut requested = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            let id = id
                .as_str()
                .ok_or_else(|| anyhow!("every recall id must be a string"))?;
            let checkpoint_id = checkpoint_from_public_id(session_id, id)?;
            if !seen.insert(checkpoint_id) {
                continue;
            }
            let (unmasked_order, row_tokens, retired) = tx
                .query_row(
                    "SELECT m.unmasked_order, m.token_count, EXISTS(
                         SELECT 1 FROM live_compact_checkpoints retired
                         WHERE retired.session_id = m.session_id AND retired.kind = 'cut'
                           AND retired.result_seq >= c.result_seq)
                     FROM memory_blocks m
                     JOIN live_compact_checkpoints c ON c.id = m.checkpoint_id
                     WHERE m.session_id = ?1 AND m.checkpoint_id = ?2",
                    params![session_id, checkpoint_id],
                    |row| {
                        Ok((
                            row.get::<_, Option<i64>>(0)?,
                            row.get::<_, Option<i64>>(1)?,
                            row.get::<_, bool>(2)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| {
                    anyhow!("memory id {id:?} does not belong to session {session_id}")
                })?;
            if retired {
                bail!("memory id {id:?} was retired by a later cut checkpoint");
            }
            requested.push(RequestedBlock {
                checkpoint_id,
                id: id.to_string(),
                unmasked: unmasked_order.is_some(),
                tokens: row_tokens,
            });
        }

        ensure_state(&tx, session_id)?;
        let generation = advance_generation(&tx, session_id)?;
        let mut next_order = read_state(&tx, session_id)?.next_unmasked_order;
        let mut recalled = Vec::new();
        let mut recalled_tokens: Option<i64> = Some(0);
        for block in requested {
            let following_order = next_order.checked_add(1).ok_or_else(|| {
                anyhow!("memory unmasked order overflow for session {session_id}")
            })?;
            let changed = tx.execute(
                "UPDATE memory_blocks SET unmasked_order = ?3
                 WHERE session_id = ?1 AND checkpoint_id = ?2",
                params![session_id, block.checkpoint_id, next_order],
            )?;
            if changed != 1 {
                bail!("memory block {} changed while being recalled", block.id);
            }
            if !block.unmasked {
                record_view_event(
                    &tx,
                    session_id,
                    block.checkpoint_id,
                    UNMASK,
                    RECALL_CAUSE,
                    generation,
                )?;
                match (recalled_tokens.as_mut(), block.tokens) {
                    (Some(total), Some(tokens)) => *total = total.saturating_add(tokens),
                    // Unmeasured: the next request's visible count is the only honest answer.
                    _ => recalled_tokens = None,
                }
                recalled.push(block.id);
            }
            next_order = following_order;
        }
        tx.execute(
            "UPDATE memory_state SET next_unmasked_order = ?2 WHERE session_id = ?1",
            params![session_id, next_order],
        )?;
        let unmasked_tokens = if maximum_tokens.is_some() {
            match (projected_unmasked_tokens(&tx, session_id)?, recalled_tokens) {
                (Some(tokens), Some(extra)) => Some(tokens.saturating_add(extra)),
                _ => None,
            }
        } else {
            None
        };
        let auto_masked = enforce_limit_at_generation(
            &tx,
            session_id,
            maximum_tokens,
            unmasked_tokens,
            RECALL_CAUSE,
            generation,
        )?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        let output = serde_json::json!({
            "recalled": &recalled,
            "auto_masked": &auto_masked,
            "view_generation": view_generation,
        })
        .to_string();
        let mut result = content.clone();
        result["output"] = Value::String(output.clone());
        let result_seq = Self::append_message_conn(&tx, session_id, Kind::ToolResult, &result)?;
        tx.commit()?;
        Ok(MemoryRecall {
            output,
            result_seq,
            recalled,
            auto_masked,
            view_generation,
        })
    }

    /// Reads one immutable request snapshot; retries never ask for the current view again.
    pub fn memory_view(
        &self,
        session_id: i64,
        upto_seq: i64,
    ) -> anyhow::Result<crate::llm::MemoryView> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let generation = connection
            .query_row(
                "SELECT view_generation FROM memory_state WHERE session_id = ?1",
                params![session_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        // Never the last row stored: that one may have no wire form. See `store::SENDABLE_ROW`.
        let tape_end = connection.query_row(
            &format!(
                "SELECT COALESCE(MAX(seq), 0) FROM messages
                  WHERE session_id = ?1 AND seq <= ?2 AND {}",
                crate::store::SENDABLE_ROW
            ),
            params![session_id, upto_seq],
            |row| row.get::<_, i64>(0),
        )?;
        let mut statement = connection.prepare(
            "SELECT m.checkpoint_id, m.source_after_seq, m.cutoff_seq
             FROM memory_blocks m
             JOIN live_compact_checkpoints c ON c.id = m.checkpoint_id
             WHERE m.session_id = ?1 AND m.unmasked_order IS NULL
               AND c.result_seq <= ?2
               AND c.result_seq > COALESCE((
                   SELECT MAX(retired.result_seq) FROM live_compact_checkpoints retired
                   WHERE retired.session_id = m.session_id AND retired.kind = 'cut'
                     AND retired.result_seq <= ?2), 0)
             ORDER BY m.source_after_seq, m.checkpoint_id",
        )?;
        let rows = statement.query_map(params![session_id, upto_seq], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut masked = Vec::new();
        for row in rows {
            let (checkpoint_id, source_after_seq, cutoff_seq) = row?;
            let start_seq = source_after_seq
                .checked_add(1)
                .ok_or_else(|| anyhow!("memory source range overflow"))?;
            masked.push(crate::llm::MemoryMaskSpan {
                memory_id: public_id(session_id, checkpoint_id),
                start_seq,
                end_seq: cutoff_seq,
            });
        }
        Ok(crate::llm::MemoryView {
            upto_seq: tape_end,
            view_generation: nonnegative(generation, "memory view generation")?,
            masked,
        })
    }

    /// Applies the visible-token limit without appending a tool result.
    ///
    /// # Invariant
    ///
    /// A view that already fits the budget changes neither visibility nor generation.
    pub fn enforce_limit(
        &self,
        session_id: i64,
        max_unmasked_tokens: Option<u64>,
        cause: &str,
        mode: crate::live_compact::CompactMode,
    ) -> anyhow::Result<LimitEnforced> {
        let maximum_tokens = max_unmasked_tokens
            .map(|value| crate::memory::maximum(value))
            .transpose()?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        if mode == crate::live_compact::CompactMode::Diff {
            let state = read_state(&tx, session_id)?;
            let visible = projected_unmasked_tokens(&tx, session_id)?;
            if !maximum_tokens.is_some_and(|limit| visible.unwrap_or(0) > limit) {
                return Ok(LimitEnforced {
                    auto_masked: Vec::new(),
                    view_generation: nonnegative(state.view_generation, "memory view generation")?,
                });
            }
            let generation = advance_generation(&tx, session_id)?;
            let auto_masked = enforce_diff_limit(&tx, session_id, maximum_tokens)?;
            let view_generation = nonnegative(generation, "memory view generation")?;
            tx.commit()?;
            return Ok(LimitEnforced {
                auto_masked,
                view_generation,
            });
        }
        let state = read_state(&tx, session_id)?;
        let unmasked_tokens = if maximum_tokens.is_some() {
            projected_unmasked_tokens(&tx, session_id)?
        } else {
            None
        };
        let over_tokens = state.unmasked_count > 0
            && maximum_tokens
                .is_some_and(|limit| unmasked_tokens.unwrap_or(0).saturating_sub(limit) > 0);
        if !over_tokens {
            return Ok(LimitEnforced {
                auto_masked: Vec::new(),
                view_generation: nonnegative(state.view_generation, "memory view generation")?,
            });
        }
        let generation = advance_generation(&tx, session_id)?;
        let auto_masked = enforce_limit_at_generation(
            &tx,
            session_id,
            maximum_tokens,
            unmasked_tokens,
            cause,
            generation,
        )?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        tx.commit()?;
        Ok(LimitEnforced {
            auto_masked,
            view_generation,
        })
    }

    /// The session's adaptive visible limit, started at the provider's ceiling.
    ///
    /// # Invariant
    ///
    /// Never above `ceiling`: a stored value outliving a smaller roster entry is
    /// clamped here, so a changed provider cannot inherit an old promise.
    pub fn unmasked_ctx_limit(&self, session_id: i64, ceiling: u64) -> anyhow::Result<u64> {
        let ceiling_tokens = maximum(ceiling)?;
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        ensure_state(&connection, session_id)?;
        let (stored, _) = stored_limit(&connection, session_id)?;
        Ok(stored.unwrap_or(ceiling_tokens).clamp(1, ceiling_tokens) as u64)
    }

    /// One explicit capacity refusal halves the limit and evicts down to it.
    ///
    /// # Invariant
    ///
    /// The limit never drops below the ordinary tail, which masking cannot remove, so
    /// a refusal that leaves the visible set unchanged reports `lowered == false` and
    /// the turn fails rather than halving forever.
    pub fn record_capacity_refusal(
        &self,
        session_id: i64,
        ceiling: u64,
        mode: crate::live_compact::CompactMode,
    ) -> anyhow::Result<RefusalEnforced> {
        let ceiling_tokens = maximum(ceiling)?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        let (stored, _) = stored_limit(&tx, session_id)?;
        let current = stored.unwrap_or(ceiling_tokens).clamp(1, ceiling_tokens);
        let target = halved_limit(current, 1);
        let mut visible = projected_unmasked_tokens(&tx, session_id)?;
        let mut generation = read_state(&tx, session_id)?.view_generation;
        let mut auto_masked = Vec::new();
        if visible.is_some_and(|visible| visible > target) {
            generation = advance_generation(&tx, session_id)?;
            if mode == crate::live_compact::CompactMode::Diff {
                auto_masked = enforce_diff_limit(&tx, session_id, Some(target))?;
                visible = projected_unmasked_tokens(&tx, session_id)?;
            } else {
                loop {
                    let Some((id, tokens)) =
                        mask_fifo_head(&tx, session_id, REFUSAL_CAUSE, generation)?
                    else {
                        break;
                    };
                    if let (Some(visible), Some(tokens)) = (visible.as_mut(), tokens) {
                        *visible = visible.saturating_sub(tokens).max(0);
                    }
                    auto_masked.push(id);
                    if visible.is_some_and(|visible| visible <= target) {
                        break;
                    }
                }
                tx.execute(
                    "UPDATE memory_state SET unmasked_tokens = ?2 WHERE session_id = ?1",
                    params![session_id, visible],
                )?;
            }
        }
        let limit = halved_limit(current, visible.unwrap_or(0));
        let lowered = limit < current;
        tx.execute(
            "UPDATE memory_state SET unmasked_ctx_limit = ?2, unmasked_ctx_streak = 0
             WHERE session_id = ?1",
            params![session_id, limit],
        )?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        tx.commit()?;
        Ok(RefusalEnforced {
            limit: u64::try_from(limit).unwrap_or(0),
            lowered,
            auto_masked,
            view_generation,
        })
    }

    /// Counts one successful request; every third grows the limit back one step.
    ///
    /// # Invariant
    ///
    /// Success is counted, never assumed: the limit moves only on the configured
    /// streak, and never past the provider's ceiling.
    pub fn record_unmasked_success(
        &self,
        session_id: i64,
        ceiling: u64,
    ) -> anyhow::Result<Option<u64>> {
        let ceiling_tokens = maximum(ceiling)?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        let (stored, streak) = stored_limit(&tx, session_id)?;
        let limit = stored.unwrap_or(ceiling_tokens).clamp(1, ceiling_tokens);
        if streak + 1 < SUCCESS_STREAK_TO_GROW {
            tx.execute(
                "UPDATE memory_state SET unmasked_ctx_streak = ?2 WHERE session_id = ?1",
                params![session_id, streak + 1],
            )?;
            tx.commit()?;
            return Ok(None);
        }
        let grown = grown_limit(limit, ceiling_tokens);
        tx.execute(
            "UPDATE memory_state SET unmasked_ctx_limit = ?2, unmasked_ctx_streak = 0
             WHERE session_id = ?1",
            params![session_id, grown],
        )?;
        tx.commit()?;
        Ok((grown > limit).then(|| u64::try_from(grown).unwrap_or(0)))
    }

    /// Clears tokenization-specific measurements when a session changes models.
    pub fn invalidate_memory_tokens(&self, session_id: i64) -> anyhow::Result<()> {
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        tx.execute(
            "UPDATE memory_state SET unmasked_tokens = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "UPDATE memory_blocks SET token_count = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Persists provider-tokenized block sizes for later recall-budget arithmetic.
    pub fn note_memory_tokens(
        &self,
        session_id: i64,
        measurements: &[crate::llm::MemoryTokenUsage],
        unmasked_tokens: u64,
    ) -> anyhow::Result<()> {
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        tx.execute(
            "UPDATE memory_state SET unmasked_tokens = ?2 WHERE session_id = ?1",
            params![session_id, maximum(unmasked_tokens)?],
        )?;
        for measurement in measurements {
            let tokens = maximum(measurement.tokens)?;
            if let Some(rest) = measurement.memory_id.strip_prefix("file:") {
                let (range_id, seq) = file_span_id(rest)?;
                tx.execute(
                    "UPDATE file_reads SET token_count = ?3
                     WHERE session_id = ?1 AND seq = ?2 AND range_id = ?4",
                    params![session_id, seq, tokens, range_id],
                )?;
                tx.execute(
                    "UPDATE file_ranges SET token_count = (
                         SELECT COALESCE(SUM(fr.token_count), 0) FROM file_reads fr
                         WHERE fr.range_id = file_ranges.range_id
                           AND fr.seq IN (file_ranges.base_seq, file_ranges.latest_seq))
                     WHERE range_id = ?1",
                    params![range_id],
                )?;
                continue;
            }
            if let Some(rest) = measurement.memory_id.strip_prefix("call:") {
                let (memory_id, seq) = file_span_id(rest)?;
                tx.execute(
                    "UPDATE call_memory_rows SET token_count = ?3
                     WHERE session_id = ?1 AND seq = ?2 AND memory_id = ?4",
                    params![session_id, seq, tokens, memory_id],
                )?;
                tx.execute(
                    "UPDATE call_memories SET token_count = (
                         SELECT COALESCE(SUM(cr.token_count), 0) FROM call_memory_rows cr
                         WHERE cr.memory_id = call_memories.memory_id)
                     WHERE memory_id = ?1",
                    params![memory_id],
                )?;
                continue;
            }
            let checkpoint_id = checkpoint_from_public_id(session_id, &measurement.memory_id)?;
            let changed = tx.execute(
                "UPDATE memory_blocks SET token_count = ?3
                 WHERE session_id = ?1 AND checkpoint_id = ?2",
                params![session_id, checkpoint_id, tokens],
            )?;
            if changed != 1 {
                bail!(
                    "provider reported memory id {:?}, which session {session_id} does not own",
                    measurement.memory_id
                );
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The base text a file range last sent in full, and whether the range is visible.
    pub fn file_range_base(
        &self,
        session_id: i64,
        machine: &str,
        path: &str,
        start_line: i64,
        end_line: i64,
    ) -> anyhow::Result<Option<(String, bool)>> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let row = connection
            .query_row(
                "SELECT base_content, visible_order IS NOT NULL FROM file_ranges
                 WHERE session_id = ?1 AND machine = ?2 AND path = ?3
                   AND start_line = ?4 AND end_line = ?5",
                params![session_id, machine, path, start_line, end_line],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// Appends a full read of a range: a new range, or a fresh base for a dropped one.
    ///
    /// # Invariant
    ///
    /// The tape is append-only. Re-basing moves `base_seq` forward, so the range's older
    /// rows fall below it and the view masks them; the new base joins the unmasked tail.
    pub fn register_file_range(
        &self,
        session_id: i64,
        seq: i64,
        machine: &str,
        path: &str,
        start_line: i64,
        end_line: i64,
        content: &str,
        max_unmasked_tokens: Option<u64>,
    ) -> anyhow::Result<LimitEnforced> {
        let maximum_tokens = max_unmasked_tokens.map(maximum).transpose()?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        let tokens = estimate_tokens(content);
        tx.execute(
            "INSERT INTO file_ranges
             (session_id, machine, path, start_line, end_line, base_content, base_seq,
              latest_seq, visible_order, token_count, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, NULL, ?8, ?9)
             ON CONFLICT(session_id, machine, path, start_line, end_line) DO UPDATE SET
               base_content = excluded.base_content, base_seq = excluded.base_seq,
               latest_seq = excluded.latest_seq,
               token_count = excluded.token_count, updated_at = excluded.updated_at",
            params![
                session_id,
                machine,
                path,
                start_line,
                end_line,
                content,
                seq,
                tokens,
                crate::store::now_millis()
            ],
        )?;
        let range_id = range_id_of(&tx, session_id, machine, path, start_line, end_line)?;
        tx.execute(
            "INSERT INTO file_reads (session_id, seq, range_id, token_count) VALUES (?1, ?2, ?3, ?4)",
            params![session_id, seq, range_id, tokens],
        )?;
        let generation = advance_generation(&tx, session_id)?;
        let next_order = read_state(&tx, session_id)?.next_unmasked_order;
        tx.execute(
            "UPDATE file_ranges SET visible_order = ?2 WHERE range_id = ?1",
            params![range_id, next_order],
        )?;
        tx.execute(
            "UPDATE memory_state SET next_unmasked_order = ?2 WHERE session_id = ?1",
            params![session_id, next_order.saturating_add(1)],
        )?;
        let auto_masked = enforce_diff_limit(&tx, session_id, maximum_tokens)?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        tx.commit()?;
        Ok(LimitEnforced {
            auto_masked,
            view_generation,
        })
    }

    /// Appends a diff row to a visible range and moves the range to the unmasked tail.
    pub fn record_file_diff(
        &self,
        session_id: i64,
        seq: i64,
        machine: &str,
        path: &str,
        start_line: i64,
        end_line: i64,
        diff_text: &str,
        max_unmasked_tokens: Option<u64>,
    ) -> anyhow::Result<LimitEnforced> {
        let maximum_tokens = max_unmasked_tokens.map(maximum).transpose()?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        let range_id = range_id_of(&tx, session_id, machine, path, start_line, end_line)?;
        let tokens = estimate_tokens(diff_text);
        tx.execute(
            "INSERT INTO file_reads (session_id, seq, range_id, token_count) VALUES (?1, ?2, ?3, ?4)",
            params![session_id, seq, range_id, tokens],
        )?;
        tx.execute(
            "UPDATE file_ranges SET latest_seq = ?2, updated_at = ?3,
               token_count = (SELECT COALESCE(SUM(fr.token_count), 0) FROM file_reads fr
                              WHERE fr.range_id = file_ranges.range_id
                                AND fr.seq IN (file_ranges.base_seq, ?2))
             WHERE range_id = ?1",
            params![range_id, seq, crate::store::now_millis()],
        )?;
        let generation = advance_generation(&tx, session_id)?;
        let next_order = read_state(&tx, session_id)?.next_unmasked_order;
        tx.execute(
            "UPDATE file_ranges SET visible_order = ?2 WHERE range_id = ?1",
            params![range_id, next_order],
        )?;
        tx.execute(
            "UPDATE memory_state SET next_unmasked_order = ?2 WHERE session_id = ?1",
            params![session_id, next_order.saturating_add(1)],
        )?;
        let auto_masked = enforce_diff_limit(&tx, session_id, maximum_tokens)?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        tx.commit()?;
        Ok(LimitEnforced {
            auto_masked,
            view_generation,
        })
    }

    /// Attaches the reasoning that led to a call to that call, as one maskable block.
    ///
    /// # Invariant
    ///
    /// The call row is the handle and stays visible; only reasoning rows mask. Repeating a
    /// call unmasks the thought attached to its earlier occurrence, so thinking is recovered
    /// by redoing the act it produced. The block just registered is never an eviction head:
    /// the current round's tail is not evictable.
    pub fn register_call_memory(
        &self,
        session_id: i64,
        call_seq: i64,
        call_key: u64,
        max_unmasked_tokens: Option<u64>,
    ) -> anyhow::Result<LimitEnforced> {
        let maximum_tokens = max_unmasked_tokens.map(maximum).transpose()?;
        let connection = self.picture_conn();
        let mut connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let tx = connection.transaction()?;
        ensure_state(&tx, session_id)?;
        let boundary: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM messages
             WHERE session_id = ?1 AND kind = 'tool_call' AND seq < ?2",
            params![session_id, call_seq],
            |row| row.get(0),
        )?;
        let mut statement = tx.prepare(
            "SELECT seq, content FROM messages
             WHERE session_id = ?1 AND kind = 'reasoning' AND seq > ?2 AND seq < ?3
               AND content IS NOT NULL ORDER BY seq",
        )?;
        let thoughts: Vec<(i64, i64)> = statement
            .query_map(params![session_id, boundary, call_seq], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| row.map(|(seq, text)| (seq, estimate_tokens(&text))))
            .collect::<rusqlite::Result<_>>()?;
        drop(statement);
        let mut order = read_state(&tx, session_id)?.next_unmasked_order;
        if !thoughts.is_empty() {
            let total: i64 = thoughts.iter().map(|(_, tokens)| tokens).sum();
            tx.execute(
                "INSERT INTO call_memories
                 (session_id, call_key, call_seq, visible_order, token_count, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    call_key as i64,
                    call_seq,
                    order,
                    total,
                    crate::store::now_millis()
                ],
            )?;
            order = order.saturating_add(1);
            let memory_id = tx.last_insert_rowid();
            for (seq, tokens) in &thoughts {
                tx.execute(
                    "INSERT INTO call_memory_rows (session_id, seq, memory_id, token_count)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![session_id, seq, memory_id, tokens],
                )?;
            }
        }
        // The same act again: its earlier thought returns at the tail of the queue.
        let mut recall = tx.prepare(
            "SELECT memory_id FROM call_memories
             WHERE session_id = ?1 AND call_key = ?2 AND call_seq != ?3
               AND visible_order IS NULL ORDER BY call_seq",
        )?;
        let returning: Vec<i64> = recall
            .query_map(params![session_id, call_key as i64, call_seq], |row| {
                row.get(0)
            })?
            .collect::<rusqlite::Result<_>>()?;
        drop(recall);
        for memory_id in returning {
            tx.execute(
                "UPDATE call_memories SET visible_order = ?2 WHERE memory_id = ?1",
                params![memory_id, order],
            )?;
            order = order.saturating_add(1);
        }
        tx.execute(
            "UPDATE memory_state SET next_unmasked_order = ?2 WHERE session_id = ?1",
            params![session_id, order],
        )?;
        let generation = advance_generation(&tx, session_id)?;
        let auto_masked = enforce_diff_limit(&tx, session_id, maximum_tokens)?;
        let view_generation = nonnegative(generation, "memory view generation")?;
        tx.commit()?;
        Ok(LimitEnforced {
            auto_masked,
            view_generation,
        })
    }

    /// Diff mode's masked view: a dropped range's rows and any re-base-superseded row.
    pub fn diff_memory_view(
        &self,
        session_id: i64,
        upto_seq: i64,
    ) -> anyhow::Result<crate::llm::MemoryView> {
        let connection = self.picture_conn();
        let connection = connection.lock().unwrap_or_else(|error| error.into_inner());
        let generation = connection
            .query_row(
                "SELECT view_generation FROM memory_state WHERE session_id = ?1",
                params![session_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        let tape_end = connection.query_row(
            &format!(
                "SELECT COALESCE(MAX(seq), 0) FROM messages
                  WHERE session_id = ?1 AND seq <= ?2 AND {}",
                crate::store::SENDABLE_ROW
            ),
            params![session_id, upto_seq],
            |row| row.get::<_, i64>(0),
        )?;
        let mut statement = connection.prepare(
            "SELECT fr.seq, fr.range_id FROM file_reads fr
             JOIN file_ranges r ON r.range_id = fr.range_id
             WHERE r.session_id = ?1 AND fr.seq <= ?2
               AND (r.visible_order IS NULL
                    OR (fr.seq != r.base_seq AND fr.seq != r.latest_seq))
             ORDER BY fr.seq",
        )?;
        let rows = statement.query_map(params![session_id, upto_seq], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut masked = Vec::new();
        for row in rows {
            let (seq, range_id) = row?;
            masked.push(crate::llm::MemoryMaskSpan {
                memory_id: format!("file:{range_id}:{seq}"),
                start_seq: seq,
                end_seq: seq,
            });
        }
        let mut thoughts = connection.prepare(
            "SELECT cr.seq, cr.memory_id FROM call_memory_rows cr
             JOIN call_memories m ON m.memory_id = cr.memory_id
             WHERE m.session_id = ?1 AND cr.seq <= ?2 AND m.visible_order IS NULL
             ORDER BY cr.seq",
        )?;
        let thought_rows = thoughts.query_map(params![session_id, upto_seq], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in thought_rows {
            let (seq, memory_id) = row?;
            masked.push(crate::llm::MemoryMaskSpan {
                memory_id: format!("call:{memory_id}:{seq}"),
                start_seq: seq,
                end_seq: seq,
            });
        }
        Ok(crate::llm::MemoryView {
            upto_seq: tape_end,
            view_generation: nonnegative(generation, "memory view generation")?,
            masked,
        })
    }
}

/// A range's stable rowid, by its key.
fn range_id_of(
    conn: &Connection,
    session_id: i64,
    machine: &str,
    path: &str,
    start_line: i64,
    end_line: i64,
) -> anyhow::Result<i64> {
    conn.query_row(
        "SELECT range_id FROM file_ranges
         WHERE session_id = ?1 AND machine = ?2 AND path = ?3 AND start_line = ?4 AND end_line = ?5",
        params![session_id, machine, path, start_line, end_line],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| anyhow!("file range {machine}:{path}[{start_line},{end_line}) is not registered"))
}

/// A cheap token estimate for a range's text; the provider's measurement refines it.
fn estimate_tokens(text: &str) -> i64 {
    (text.len() as i64 / 4).max(1)
}

/// Parses a diff-mode span id's `range_id:seq` tail (the `file:` prefix is stripped).
fn file_span_id(rest: &str) -> anyhow::Result<(i64, i64)> {
    let (range, seq) = rest
        .split_once(':')
        .ok_or_else(|| anyhow!("invalid file span id {rest:?}"))?;
    Ok((
        range
            .parse()
            .with_context(|| format!("invalid file span id {rest:?}"))?,
        seq.parse()
            .with_context(|| format!("invalid file span id {rest:?}"))?,
    ))
}

/// Drops the oldest visible file ranges until the visible token count fits the limit.
///
/// # Invariant
///
/// One implementation serves every diff-mode eviction cause; a dropped range keeps its
/// rows on the tape and the view masks them. The generation is advanced by the caller.
fn enforce_diff_limit(
    conn: &Connection,
    session_id: i64,
    maximum_tokens: Option<i64>,
) -> anyhow::Result<Vec<String>> {
    let mut auto_masked = Vec::new();
    let Some(limit) = maximum_tokens else {
        return Ok(auto_masked);
    };
    let mut visible = projected_unmasked_tokens(conn, session_id)?;
    while visible.unwrap_or(0) > limit {
        // One queue, two sources. The newest thought is the round in progress, never a head.
        let head = conn
            .query_row(
                "SELECT kind, id, token_count FROM (
                   SELECT 'file' AS kind, range_id AS id, token_count, visible_order
                     FROM file_ranges WHERE session_id = ?1 AND visible_order IS NOT NULL
                   UNION ALL
                   SELECT 'call', memory_id, token_count, visible_order
                     FROM call_memories WHERE session_id = ?1 AND visible_order IS NOT NULL
                      AND call_seq < (SELECT COALESCE(MAX(call_seq), 0)
                                        FROM call_memories WHERE session_id = ?1)
                 ) ORDER BY visible_order ASC LIMIT 1",
                params![session_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((kind, id, tokens)) = head else {
            break;
        };
        let changed = if kind == "file" {
            conn.execute(
                "UPDATE file_ranges SET visible_order = NULL
                 WHERE range_id = ?1 AND visible_order IS NOT NULL",
                params![id],
            )?
        } else {
            conn.execute(
                "UPDATE call_memories SET visible_order = NULL
                 WHERE memory_id = ?1 AND visible_order IS NOT NULL",
                params![id],
            )?
        };
        if changed != 1 {
            bail!("diff FIFO head changed while enforcing session {session_id}'s limit");
        }
        auto_masked.push(format!("{kind}:{id}"));
        match (visible.as_mut(), tokens) {
            (Some(total), Some(tokens)) => *total = total.saturating_sub(tokens).max(0),
            _ => {
                visible = None;
                break;
            }
        }
    }
    conn.execute(
        "UPDATE memory_state SET unmasked_tokens = ?2 WHERE session_id = ?1",
        params![session_id, visible],
    )?;
    Ok(auto_masked)
}
