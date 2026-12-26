//! The transcript as a request reads it: one row at a time, and never all of it.
//!
//! See `docs/notes/server-store.md`.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::store::Kind;

/// A walk over one session's sendable rows in `(0, upto_index]`, oldest first.
///
/// # Invariant
///
/// What comes back is the stored item, byte for byte, except for order inside a step: a
/// step's calls come before the outputs they answered, because a request carries one
/// assistant turn, and a late output goes back with the call it answers. It holds its
/// own connection, and `upto_index` is fixed when the walk is made. See
/// `docs/notes/server-transcript.md`.
pub struct Transcript {
    conn: Connection,
    session_id: i64,
    upto_index: i64,
    after_index: i64,
    /// Permanent-prefix end and latest ordinary-round start, once compacted.
    projection: Option<(i64, i64)>,
    /// A row read ahead of the output held in front of it.
    pending: VecDeque<Row>,
    /// The rows of the window, read once by [`Transcript::load`].
    prefetched: VecDeque<Row>,
    /// The step being collected: its outputs, in the order they arrived.
    held: VecDeque<Row>,
    /// Outputs whose step is over, ready to go out before anything read after them.
    released: VecDeque<Row>,
    /// The `(turn, step)` the held outputs belong to.
    held_step: Option<(i64, i64)>,
}

/// One row as it was read, before the walk decides where it goes.
struct Row {
    index: i64,
    stored: crate::body::Stored,
    kind: Option<crate::store::Kind>,
    step: Option<(i64, i64)>,
    /// The call a row names: the call it is, or the call an output answers.
    call_id: Option<String>,
}

impl Transcript {
    /// Opens the database at `path` read-only and stands at its start.
    pub fn open(path: &Path, session_id: i64, upto_index: i64) -> anyhow::Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let latest = conn
            .query_row(
                "SELECT s.live_compact_origin_index, c.round_start_index
                 FROM live_compact_checkpoints c
                 JOIN sessions s ON s.id = c.session_id
                 WHERE c.session_id = ?1 AND c.result_index <= ?2 AND c.kind = 'cut'
                 ORDER BY c.id DESC LIMIT 1",
                params![session_id, upto_index],
                |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let projection = match latest
            .and_then(|(origin, round_start)| origin.map(|origin| (origin, round_start)))
        {
            Some((origin, round_start)) => {
                Some((whole_step_end(&conn, session_id, origin)?, round_start))
            }
            None => None,
        };
        Ok(Self {
            conn,
            session_id,
            upto_index,
            after_index: 0,
            projection,
            pending: VecDeque::new(),
            prefetched: VecDeque::new(),
            held: VecDeque::new(),
            released: VecDeque::new(),
            held_step: None,
        })
    }
}

/// Where a permanent prefix may end: `origin` moved back off a call whose output it
/// would not hold.
///
/// # Invariant
///
/// A `tool_call` never ends a prefix: its output is the row after it, so a cut there
/// withholds half a pair and the provider refuses that request. The call that opens a
/// checkpoint is the agent's own, so a checkpoint written before this rule names it,
/// and moving the cut back is what lets it be read. See
/// `docs/notes/server-live-compact.md`.
fn whole_step_end(conn: &Connection, session_id: i64, origin: i64) -> anyhow::Result<i64> {
    let end = conn.query_row(
        "SELECT COALESCE(MAX([index]), 0) FROM messages
          WHERE session_id = ?1 AND [index] <= ?2 AND kind <> 'tool_call'",
        params![session_id, origin],
        |row| row.get(0),
    )?;
    Ok(end)
}

impl Iterator for Transcript {
    type Item = anyhow::Result<crate::body::Stored>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(released) = self.released.pop_front() {
                return Some(Ok(released.stored));
            }
            let row = match self.pending.pop_front() {
                Some(row) => row,
                None => match self.read_one() {
                    Ok(Some(row)) => row,
                    Ok(None) => {
                        // The walk is over: whatever the last step still held goes out.
                        self.release(None);
                        return self.released.pop_front().map(|row| Ok(row.stored));
                    }
                    Err(e) => return Some(Err(e)),
                },
            };
            let Some(step) = self.held_step else {
                // No step is being collected: outputs wait for the calls their step has
                // yet to make, so they can go out together.
                if matches!(row.kind, Some(Kind::ToolResult))
                    && let Some(step) = row.step
                {
                    match self.call_after(row.index, step) {
                        Ok(true) => {
                            self.held_step = Some(step);
                            self.held.push_back(row);
                            continue;
                        }
                        Ok(false) => {}
                        Err(e) => return Some(Err(e)),
                    }
                }
                return Some(Ok(row.stored));
            };
            // A step is being collected: its calls go as they arrive, its outputs wait
            // until no call is left.
            if matches!(row.kind, Some(Kind::ToolCall)) && row.step == Some(step) {
                return Some(Ok(row.stored));
            }
            if !(matches!(row.kind, Some(Kind::ToolResult)) && row.step == Some(step)) {
                self.release(Some(row));
                continue;
            }
            let more = match self.call_after(row.index, step) {
                Ok(more) => more,
                Err(e) => return Some(Err(e)),
            };
            self.held.push_back(row);
            if !more {
                self.release(None);
            }
        }
    }
}

impl Transcript {
    /// Sends the held outputs, and `row` after them, before anything the walk reads
    /// next: the step they answer is over.
    ///
    /// # Invariant
    ///
    /// Every output of a step goes out before any row that follows the step, so the
    /// step's calls are all behind a reader that pairs a tool message with the call
    /// before it. Releasing one at a time puts the next call in front of the outputs
    /// it answers, which a provider reading by position refuses.
    fn release(&mut self, row: Option<Row>) {
        self.held_step = None;
        self.released.extend(self.held.drain(..));
        self.released.extend(row);
    }
}

impl Transcript {
    /// Reads the whole window in one query and says how many bytes its rows hold.
    ///
    /// # Invariant
    ///
    /// Use one query, never one per row. The old walk made 2254 asks on a 674k-token session, costing more than the send they fed. Holding the rows adds no second body because the body carries the same bytes. `LENGTH(CAST(content AS BLOB))` counts bytes; SQLite would otherwise decode all TEXT to count characters. See `docs/notes/server-body.md`.
    pub fn load(&mut self) -> anyhow::Result<(usize, usize)> {
        static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            format!(
                "SELECT [index], content, kind, display, turn, step, call_id FROM messages
              WHERE session_id = ?1 AND [index] > ?2 AND [index] <= ?3
                AND {}
                AND (?4 = 0 OR [index] <= ?5 OR [index] >= ?6
                     OR EXISTS (SELECT 1 FROM live_compact_artifacts a
                                WHERE a.session_id = messages.session_id
                                  AND a.message_index = messages.[index]))
              ORDER BY [index]",
                crate::store::SENDABLE_ROW
            )
        });
        let mut queued: VecDeque<Row> = VecDeque::new();
        let mut bytes = 0usize;
        {
            let mut statement = self.conn.prepare(SQL.as_str())?;
            let mut found = statement.query(params![
                self.session_id,
                self.after_index,
                self.upto_index,
                self.projection.is_some(),
                self.projection.map(|p| p.0).unwrap_or(0),
                self.projection.map(|p| p.1).unwrap_or(0),
            ])?;
            while let Some(row) = found.next()? {
                let index: i64 = row.get(0)?;
                let mut item: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                let kind: String = row.get(2)?;
                let display: String = row.get(3)?;
                let turn: Option<i64> = row.get(4)?;
                let step: Option<i64> = row.get(5)?;
                let call_id: Option<String> = row.get(6)?;
                let display_value: serde_json::Value =
                    serde_json::from_str(&display).unwrap_or_default();
                // The attachments ride in `display`, what the row recorded: a copy is read
                // when a request is built.
                let attachments = match Kind::parse(&kind) {
                    Some(Kind::Text | Kind::Inject | Kind::ToolResult) => {
                        crate::store::attachments_of(&display_value)
                    }
                    _ => Vec::new(),
                };
                // Invariant: display text stays raw.

                // Projection adds the harness marker by authorship. Only harness
                // rows infer render metadata from a channel envelope.
                let parsed_kind = Kind::parse(&kind);
                let harness_row = parsed_kind
                    .is_some_and(|kind| crate::store::said_by_harness(kind, &display_value));
                let rendered_text = parsed_kind == Some(Kind::Text)
                    && display_value
                        .get("role")
                        .and_then(serde_json::Value::as_str)
                        == Some("user")
                    && display_value.get("render").is_some();
                if parsed_kind == Some(Kind::Inject) || rendered_text || harness_row {
                    let mut value = display_value.clone();
                    if parsed_kind == Some(Kind::Inject)
                        && value.get("render").is_none()
                        && crate::store::said_by_harness(Kind::Inject, &value)
                    {
                        let render = value
                            .get("text")
                            .and_then(serde_json::Value::as_str)
                            .and_then(|text| {
                                crate::store::injected_tool_result(text, &format!("row:{index}"))
                            });
                        if let Some(render) = render
                            && let Some(object) = value.as_object_mut()
                        {
                            object.insert("render".to_string(), serde_json::json!(render));
                        }
                    }
                    if (value.get("render").is_some() || harness_row)
                        && let Some(kind) = parsed_kind
                        && let Some(wire) = crate::store::wire_item(kind, &value)
                    {
                        item = wire.to_string();
                    }
                }
                bytes += item.len();
                queued.push_back(Row {
                    index,
                    stored: crate::body::Stored {
                        index,
                        item,
                        attachments,
                    },
                    kind: Kind::parse(&kind),
                    step: turn.zip(step),
                    call_id,
                });
            }
        }
        let ordered = attach_late_outputs(queued.into_iter().collect());
        let count = ordered.len();
        self.prefetched = ordered.into();
        Ok((bytes, count))
    }

    /// The next stored row. [`Transcript::load`] read the window whole, so this ordering asks nothing of the database.
    fn read_one(&mut self) -> anyhow::Result<Option<Row>> {
        Ok(self.prefetched.pop_front())
    }

    /// Whether `step` still has a call to make after `index`: what an output at `index`
    /// is waiting for.
    fn call_after(&self, index: i64, step: (i64, i64)) -> anyhow::Result<bool> {
        let found = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages
                             WHERE session_id = ?1 AND turn = ?2 AND step = ?3
                               AND kind = 'tool_call' AND [index] > ?4)",
            params![self.session_id, step.0, step.1, index],
            |row| row.get::<_, bool>(0),
        )?;
        Ok(found)
    }
}

/// Puts an output a repair wrote after a later row back with the step it answers.
///
/// # Invariant
///
/// A provider pairs an output with the call before it, so `call, row, output` is a
/// request every provider refuses. Such an output goes to the end of its call's block,
/// and the rows it was stored after follow. The call a result names decides the block,
/// never a step label, which repeats across runs. See `docs/notes/server-transcript.md`.
fn attach_late_outputs(rows: Vec<Row>) -> Vec<Row> {
    let mut blocks: Vec<Vec<Row>> = Vec::new();
    let mut call_block: HashMap<String, usize> = HashMap::new();
    // One label is one run's step: a later run reuses it, so only the row right
    // behind it joins.
    let mut current: Option<(i64, i64)> = None;
    for row in rows {
        let step = row.step;
        let answers = match (row.kind, row.call_id.as_deref()) {
            (Some(Kind::ToolResult), Some(call_id)) => call_block.get(call_id).copied(),
            _ => None,
        };
        if let Some(at) = answers
            && let Some(block) = blocks.get_mut(at)
        {
            block.push(row);
            continue;
        }
        let calls = match (row.kind, row.call_id.clone()) {
            (Some(Kind::ToolCall), Some(call_id)) => Some(call_id),
            _ => None,
        };
        if let Some(block) = blocks.last_mut()
            && step.is_some()
            && step == current
        {
            block.push(row);
        } else {
            current = step;
            blocks.push(vec![row]);
        }
        if let Some(call_id) = calls
            && let Some(at) = blocks.len().checked_sub(1)
        {
            call_block.insert(call_id, at);
        }
    }
    blocks.into_iter().flatten().collect()
}
