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
