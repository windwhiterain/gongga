//! SPEC's Goal: a session's standing instruction, kept until somebody stops it.
//!
//! See `docs/notes/server-goal.md`.
//!
//! # Invariant
//!
//! A goal is a row and an epilogue, never a timer: every turn's end reads the row and
//! starts the next turn, so the chain has no last link to keep alive. A stop leaves the
//! row, and the next start continues it the way it continues a turn.

use serde_json::json;

/// Whether a session keeps answering its goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The next turn this session is idle for belongs to the goal.
    Running,
    /// The goal is kept, and no turn is started for it.
    Paused,
}

impl State {
    /// The word a stored row keeps and a client compares (`protocol::GOAL_RUNNING`).
    pub const RUNNING: &'static str = protocol::GOAL_RUNNING;
    pub const PAUSED: &'static str = "paused";

    pub fn as_str(self) -> &'static str {
        match self {
            State::Running => Self::RUNNING,
            State::Paused => Self::PAUSED,
        }
    }

    /// Reads a stored word; one this build cannot read leaves the goal paused.
    ///
    /// # Invariant
    ///
    /// Paused is the safe side of an unknown word: the other side starts a turn, and a
    /// goal this build does not understand must not spend one.
    pub fn of(column: Option<&str>) -> State {
        match column.map(str::trim) {
            Some(word) if word.eq_ignore_ascii_case(Self::RUNNING) => State::Running,
            _ => State::Paused,
        }
    }
}

/// One session's goal, as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub session: String,
    pub prompt: String,
    pub state: State,
    pub updated_at: i64,
}

impl Goal {
    /// The row a `ls_goal` answer and a `set_goal` acknowledgement publish.
    ///
    /// # Invariant
    ///
    /// `state` and never a negated `paused`: the switch is the command's spelling, and a
    /// reader comparing two rows would otherwise have to un-negate a boolean.
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "session": self.session,
            "prompt": self.prompt,
            "state": self.state.as_str(),
            "updated_at": self.updated_at,
        })
    }
}
