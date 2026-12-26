//! Wire protocol and reliable-UDP transport for the server, CLI and TUI.
//! See `docs/notes/protocol-lib.md`.

/// Which code this is: the commit, one id for all three programs.
///
/// # Invariant
///
/// The whole identity, and the only one. "Are these three one build" is then a
/// comparison rather than a guess, and a bug report carries the answer instead of
/// a release number that cannot tell two builds of that release apart.
pub const BUILD: &str = env!("GONGGA_BUILD");

/// What `--version` answers: which code this is, and nothing else.
///
/// # Invariant
///
/// `BUILD` alone. `0.2.0` is a release number that cannot tell two builds of one
/// release apart, so it is a second thing to read and a weaker answer than the
/// commit it would sit next to. One identity, one line, every program.
pub fn version_line() -> &'static str {
    BUILD
}

pub mod argschema;
pub mod argtype;
pub mod channel;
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
    Cmd, CmdArg, CommandSpec, CommandTarget, CompletionSource, DEFAULT_BOX_EDGE, Delta, Event,
    Field, GOAL_RUNNING, Given, Head, HeadKind, LiveCompactState, LogLevel, ModelInfo, NONE_VALUE,
    Operation, PROTOCOL_VERSION, PathMark, Quota, REPLAY_TURN, ResponseEvent, ResponsePart,
    SERVER_STOP, SHOW_VALUES, SelectGesture, ServerInfo, ServerMessage, SessionInfo, SessionStatus,
    THINKING_DEFAULT, ToolAnswerEvent, ToolCallEvent, ToolStream, TurnOutcome, Usage, UsageEvent,
    Worktree, client_commands, decode_client, decode_server, encode_client, encode_server, spent,
};
pub use reference::{Reference, Written, local_machine, meta_prefix, split_machine, written};
