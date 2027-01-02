//! Wire protocol and reliable-UDP transport for the server, CLI and TUI.
//! See `docs/notes/protocol-lib.md`.

/// What `--version` answers: this build's package version, and nothing else.
///
/// # Invariant
///
/// One line, every program, read from the package version; no compile-time
/// checkout identity.
pub fn version_line() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub mod argschema;
pub mod argtype;
pub mod channel;
pub mod evolve;
pub mod frame;
pub mod marks;
pub mod message;
pub mod reference;
pub mod retry;

pub use channel::{
    Channel, ChannelConfig, ChannelError, ChannelSink, ChannelStream, MAX_MESSAGE_LEN, Role,
    accept, connect,
};
pub use marks::{json_path_marks, typed_paths};
pub use message::{
    Accepts, ArgSpec, Args, BLOCK_SIZES, BOX_EDGES, COMMAND_CALL_PREFIX, ClientInfo, ClientMessage,
    Cmd, CmdArg, CommandSpec, CommandTarget, CompletionSource, DEFAULT_BOX_EDGE,
    DEFAULT_OUTLINE_WIDTH, Delta, Event, Field, GOAL_RUNNING, Given, Head, HeadKind,
    LiveCompactState, LogLevel, ModelInfo, NONE_VALUE, OUTLINE_WIDTHS, Operation, OutlineNode,
    PROTOCOL_VERSION, PathMark, Quota, REPLAY_TURN, ResponseEvent, ResponsePart, SERVER_STOP,
    SHOW_VALUES, SelectGesture, ServerInfo, ServerMessage, SessionInfo, SessionStatus,
    THINKING_DEFAULT, ToolAnswerEvent, ToolCallEvent, ToolStream, TurnOutcome, Usage, UsageEvent,
    Worktree, client_commands, decode_client, decode_server, encode_client, encode_server, spent,
};
pub use reference::{Reference, Written, local_machine, meta_prefix, split_machine, written};

/// Whether `name` is `path` itself or stands below it, by whole `/` segments.
///
/// # Invariant
///
/// The boundary is a segment, never a letter: `work/a` covers `work/a` and
/// `work/a/b`, and never `work/ab`. One rule for every path-keyed relation -- the
/// session namespace, a path mark, a list filter -- so two of them cannot disagree
/// about which names a path holds.
pub fn under_path(name: &str, path: &str) -> bool {
    name == path
        || name
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a marked path covers `name`: the name itself or one of its ancestors is
/// marked. See [`under_path`].
///
/// # Invariant
///
/// One lookup per segment of `name`, never a scan of the marks: the prefix of a name
/// is the only place a mark that covers it can stand, so the walk and
/// [`under_path`] answer the same thing.
pub fn marked_by(name: &str, marks: &std::collections::BTreeSet<String>) -> bool {
    marks.contains(name)
        || name
            .match_indices('/')
            .any(|(at, _)| marks.contains(&name[..at]))
}
