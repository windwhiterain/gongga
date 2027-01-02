//! JSON event vocabulary, shared by the server, the CLI and the TUI.
//!
//! See `docs/notes/protocol-message.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 15: path marks as server state: `Event::MarkPath`, `Operation::MarkPath`,
/// `Hello::marks`.
pub const PROTOCOL_VERSION: u32 = 15;

/// One command's arguments: SPEC's `Cmd.args` is `dict[str, any]`.
///
/// # Invariant
///
/// A value is what the caller stated, never its text: a stated `null` stays `null`,
/// which is a statement of its own -- the type's empty value -- and neither the four
/// letters `null` nor the same thing as leaving the key out. See [`Given`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Args(BTreeMap<String, Value>);

/// What a call said about one argument, in the three ways a JSON object can say it.
///
/// # Invariant
///
/// The three are different instructions and none is read as another: SPEC gives an
/// argument a default (`= <session's remote>`), so saying nothing takes that default,
/// while a stated `null` is the empty value of the argument's own type (`str`'s empty
/// value is no word at all, `optional[path]`'s is no directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Given<'a> {
    /// The call did not mention it.
    Nothing,
    /// The call stated `null`.
    Null,
    /// The call stated a value.
    Value(&'a Value),
}

impl<'a> Given<'a> {
    /// The word stated, when the value is a string; `None` for nothing, `null`, and
    /// any other kind of value.
    pub fn word(&self) -> Option<&'a str> {
        match self {
            Given::Value(Value::String(word)) => Some(word.as_str()),
            _ => None,
        }
    }

    /// The count stated, when the value is a non-negative integer.
    pub fn count(&self) -> Option<u64> {
        match self {
            Given::Value(value) => value.as_u64(),
            _ => None,
        }
    }

    /// The switch stated, when the value is a boolean.
    pub fn flag(&self) -> Option<bool> {
        match self {
            Given::Value(value) => value.as_bool(),
            _ => None,
        }
    }

    /// The value stated, whatever it is.
    pub fn value(&self) -> Option<&'a Value> {
        match self {
            Given::Value(value) => Some(value),
            _ => None,
        }
    }

    /// Whether the call said anything at all, `null` included.
    pub fn stated(&self) -> bool {
        !matches!(self, Given::Nothing)
    }
}

impl Args {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// What this call said about one argument.
    pub fn given(&self, key: &str) -> Given<'_> {
        match self.0.get(key) {
            None => Given::Nothing,
            Some(Value::Null) => Given::Null,
            Some(value) => Given::Value(value),
        }
    }

    /// The word stated for one argument; a non-string value is not one.
    pub fn word(&self, key: &str) -> Option<&str> {
        self.given(key).word()
    }

    /// One argument as the JSON object a command or a tool reads.
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// The arguments as one JSON object: what a script and a subscription read.
    pub fn as_json(&self) -> Value {
        Value::Object(self.0.clone().into_iter().collect())
    }

    /// One JSON object as arguments, or why it is not one.
    pub fn from_json(value: Value) -> Result<Self, String> {
        match value {
            Value::Object(table) => Ok(Self(table.into_iter().collect())),
            Value::Null => Ok(Self::new()),
            other => Err(format!(
                "arguments are a JSON object, and this is {}",
                json_kind(&other)
            )),
        }
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.0.insert(key.into(), value.into());
    }
}

impl std::ops::Deref for Args {
    type Target = BTreeMap<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Args {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<BTreeMap<String, Value>> for Args {
    fn from(table: BTreeMap<String, Value>) -> Self {
        Self(table)
    }
}

impl FromIterator<(String, Value)> for Args {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl IntoIterator for Args {
    type Item = (String, Value);
    type IntoIter = std::collections::btree_map::IntoIter<String, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Args {
    type Item = (&'a String, &'a Value);
    type IntoIter = std::collections::btree_map::Iter<'a, String, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// The JSON kind of one value, in words: what a refusal names when it says no.
fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// SPEC's `Cmd`: one call, its arguments, and the skill it is addressed to.
///
/// # Invariant
///
/// `skill` is the whole routing decision: `None` is a command this server answers
/// itself, `Some(name)` is that skill's function `name`, with `args` as the function's
/// keyword arguments. No command wraps another call -- see `docs/notes/server-commands.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cmd {
    pub name: String,
    pub args: Args,
    pub skill: Option<String>,
}

// Client -> server

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMessage {
    /// First message on any connection; answered with `Hello` or `Denied`.
    /// See `docs/notes/protocol-message.md`.
    Hello { client: ClientInfo, key: String },
    /// A command, already parsed and with sticky arguments applied.
    Command {
        id: u64,
        name: String,
        args: Args,
        skill: Option<String>,
    },
    /// An operation, beside the commands: what a window's gestures ask for.
    Operation { id: u64, operation: Operation },
    /// The sessions whose conversation this connection renders.
    ///
    /// # Invariant
    ///
    /// The whole set, every time: the server keeps the last one stated and forwards
    /// body events only for these sessions. A connection that never states one
    /// renders nothing, so it receives the roster and its own command answers only.
    /// The set belongs to the connection, not the client, so it is stated again
    /// after every greeting. See `docs/notes/protocol-message.md`.
    Watch { sessions: Vec<String> },
    /// Polite disconnect.
    Bye,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientInfo {
    pub version: String,
    /// Free-form label shown by the server in logs, e.g. `gongga-tui/pid-1234`.
    ///
    /// # Invariant
    ///
    /// The program's own name, not the crate's: this is the half of "who asked"
    /// that a log row keeps for a `cancel`, and it names a window differently from
    /// a one-shot command and from the bundle's own `gongga`.
    pub label: String,
    /// The session whose shell started this client, when one did.
    ///
    /// # Invariant
    ///
    /// Read from the caller's own environment (`$GONGGA_SESSION`), never guessed
    /// from a name the command typed: a command that names a session acts on that
    /// one, while the *caller* is the session it was run from -- and only the
    /// process knows which. `subscribe` is what needs it: it notices the session
    /// that subscribed, not the one the pattern mentions.
    pub session: Option<String>,
    /// The program that started this one, as `name/pid`, when the platform says.
    ///
    /// # Invariant
    ///
    /// Asked of the operating system, never guessed from the environment. A row that
    /// records a `cancel` has to answer "who asked" past the client's own pid: a
    /// client started by a shell is only placeable through the shell, and a pid
    /// alone outlives nothing worth reading. See `docs/notes/protocol-message.md`.
    pub parent: Option<String>,
}

// Server -> client

/// Adjacently tagged: `Event` carries its own `t`, so internal tagging would emit `t` twice.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Greeting plus the command catalog the CLI should complete against.
    Hello {
        protocol: u32,
        /// The ship protocol this server reads: the shape of the state a client's
        /// copy of it may keep.
        ///
        /// # Invariant
        ///
        /// A copy is a copy: a client whose home was stamped with another number
        /// deletes its copies and takes the greeting again, because two shapes have
        /// no row in common. It is required in protocol 7 and compared as a number
        /// like any other. See `docs/notes/client-store.md`.
        ship: u32,
        server: ServerInfo,
        commands: Vec<CommandSpec>,
        /// Every session the server holds, each carrying its sync stamp.
        ///
        /// # Invariant
        ///
        /// A greeting is the one place the whole table is sent, because it is the one
        /// moment a client has none; every later change is one [`Event::Session`]. Each
        /// row's [`SessionInfo::transcript`] is what a client's own record is compared
        /// with, and a difference means a gap to fetch when that window is read.
        sessions: Vec<SessionInfo>,
        /// Every marked path, in name order.
        ///
        /// # Invariant
        ///
        /// The whole set, because a mark is not a fact about one session: a path
        /// marks every session under it, and a path that names no session is marked
        /// too. A greeting is the one moment a client has none; every later change is
        /// one [`Event::MarkPath`], and every pin a row is drawn with is derived from
        /// this set (`protocol::marked_by`).
        marks: Vec<String>,
        /// The models a request could run on here, and what each of them takes.
        models: Vec<ModelInfo>,
        /// The stream position this connection starts from: zero, because the
        /// counter is this connection's own.
        ///
        /// # Invariant
        ///
        /// The server numbers the events it forwards to this connection, one step
        /// each, not the events it publishes: a watch filters the stream without
        /// holing it, so a jump still means a loss. A redial starts again from
        /// zero, on any server.
        cursor: u64,
    },
    /// The key was wrong. The connection is closed right after this.
    Denied { reason: String },
    /// One streamed observable, and where it sits in the stream.
    ///
    /// # Invariant
    ///
    /// `index` is this connection's stream cursor: one counter, one step per event
    /// forwarded here, so a client that skipped one sees the jump. A watch filters
    /// what is forwarded, never the numbering. `None` is an event that is only this
    /// connection's answer -- a command's rows or its result -- and so has no place in
    /// the stream. See `docs/notes/protocol-message.md`.
    Event { index: Option<u64>, event: Event },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub version: String,
    pub pid: u32,
    pub started_at: i64,
    /// The home this server owns, so a client can tell it reached its own.
    pub home: String,
    pub cwd: String,
    pub model: String,
    /// The process this server's lifetime belongs to (`--parent`): closing it stops
    /// the server.
    pub owner: Option<u32>,
    /// The watchdog this server runs under, when it runs under one.
    ///
    /// # Invariant
    ///
    /// A front-end that starts a server is told the pid of the process it
    /// spawned, which is the watchdog and not the pid answering here. Without
    /// this, a window would read its own server as somebody else's, and a stop
    /// that kills the answering process alone would be undone by a restart.
    pub supervisor: Option<u32>,
    /// Whether this server is finishing a `cancel`: it answers for a short
    /// notice window and starts no new turn.
    ///
    /// # Invariant
    ///
    /// Stated so a window can tell "the server is stopping" from "the server is
    /// gone". Both look like silence on a wire, and a reader who has to guess
    /// guesses wrong -- a slow cancel looked exactly like a crash.
    pub draining: bool,
    /// The machines `[remotes]` names, as a caller spells them in a path.
    ///
    /// # Invariant
    ///
    /// Names, never addresses: they are what a `remote://<name>/` path is completed
    /// from and what a reader passes back, and the address behind each one stays on
    /// this side. Published here because a path is the only thing that names a
    /// machine, so a window that completes paths needs them wherever it completes one.
    /// See `docs/notes/server-remotes.md`.
    pub remotes: Vec<String>,
}

/// One event and its place in the stream: what the bus hands a subscriber.
///
/// # Invariant
///
/// The number is assigned where the event is published and never changes; it is
/// the same number [`ServerMessage::Event`] carries, so a subscriber that keeps
/// this and a client that keeps that are keeping one cursor.
#[derive(Debug, Clone)]
pub struct Delta {
    pub index: u64,
    pub event: Event,
}

/// The `events[]` stream from the SPEC.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// Echo of a command the server accepted for execution.
    Cmd {
        id: u64,
        name: String,
        args: Args,
        skill: Option<String>,
    },
    /// Terminal outcome of a command.
    CmdResult {
        id: u64,
        ok: bool,
        result: serde_json::Value,
    },
    /// Streamed model response belonging to a session.
    Response(ResponseEvent),
    /// A tool the model asked for, as the call its answer will be addressed to.
    ToolCall(ToolCallEvent),
    /// Streamed tool output (bash stdout/stderr).
    ToolAnswer(ToolAnswerEvent),
    /// One session was created or changed: its row, as the server states it.
    ///
    /// # Invariant
    ///
    /// One row, never the list. A client holds the sessions it was greeted with
    /// and applies these; the whole table is republished only by a greeting,
    /// which is the one moment a client is allowed to have none.
    Session { session: SessionInfo },
    /// A session is gone: a window named after it is emptied.
    SessionGone { name: String },
    /// One outline node's key mark changed: the marks are server state.
    ///
    /// # Invariant
    ///
    /// One node, never the list: a client applies it to the node it holds and one
    /// that draws no such window ignores it. See `docs/notes/history-outline.md`.
    OutlineMark {
        session: String,
        index: i64,
        marked: bool,
    },
    /// One path's mark changed: the marks are server state.
    ///
    /// # Invariant
    ///
    /// One path, never the list, and no session: which sessions it holds is the
    /// client's derivation (`protocol::marked_by`). A duplicate event changes
    /// nothing. See `docs/notes/server-archive.md`.
    MarkPath { path: String, marked: bool },
    /// Where one session's transcript ends: every row up to `index` is written down.
    ///
    /// # Invariant
    ///
    /// The watermark a client keeps, not a fact about a window: one that drew every
    /// event up to this has drawn every row up to `index`. It can go backwards -- a
    /// failed step's rows are truncated -- so "different" is the comparison, not
    /// "behind".
    ///
    /// `first` stated marks a *range write* `first..=index` below the end (a re-stamped
    /// head); see `docs/notes/protocol-message.md`.
    Transcript {
        session: String,
        index: i64,
        first: Option<i64>,
    },
    /// The models a request could run on here changed.
    ///
    /// # Invariant
    ///
    /// The whole list, never a delta: the roster is one file a person edits, and
    /// a reader that applied differences would have to know what it missed while
    /// it was away. What each model *takes* is not here: it is `ArgSpec.accepts`
    /// of the argument that carries it, republished by [`Self::Commands`].
    Models { models: Vec<ModelInfo> },
    /// The machine names a `remote://` path may use changed.
    ///
    /// # Invariant
    ///
    /// Names, never addresses: this is the whole completion set, published only when
    /// `update_remotes` changes it. See `docs/notes/server-remotes.md`.
    Remotes { remotes: Vec<String> },
    /// The command catalog, re-published.
    ///
    /// # Invariant
    ///
    /// A catalog is a snapshot of the roster, because an argument publishes the
    /// values it accepts. Editing `providers.toml` therefore makes the greeting's
    /// catalog stale, and this message is the whole of it again -- never a delta,
    /// for the same reason [`Self::Models`] is whole. A client that never sees one
    /// keeps the catalog it was greeted with.
    Commands { commands: Vec<CommandSpec> },
    /// A session's run state changed.
    ///
    /// # Invariant
    ///
    /// `outcome` is only there when a turn ended; `continues` is the server starting
    /// the next turn at once -- a running goal's round, or a queued message's own
    /// turn -- so a stop that carries it is a round of a run, never a session that
    /// finished. `detail` is the sentence a person reads; a reader deciding whether a
    /// stop is worth telling anyone about must not parse it.
    Status {
        session: String,
        status: SessionStatus,
        detail: Option<String>,
        outcome: Option<TurnOutcome>,
        continues: bool,
    },
    /// A line about the server, or about one session when `session` names it.
    ///
    /// # Invariant
    ///
    /// A session's line is drawn in that session's own window, so it is news the
    /// reader finds where the work is. `index` states that the line is a stored
    /// transcript row; without one it is only news and never enters the context.
    Log {
        level: LogLevel,
        message: String,
        session: Option<String>,
        index: Option<i64>,
    },
    /// What a session's last completed request measured. See [`UsageEvent`].
    Usage(UsageEvent),
    /// What is left at a provider, read at a step's end. See [`Quota`].
    Quota(Quota),
    /// One row of the server's event log, as the log keeps it.
    ///
    /// # Invariant
    ///
    /// The shape is `kind` plus a free-form `payload`, never a variant per kind: the log
    /// is append-only data, so a closed enum would mean a wire change for every new kind.
    Record {
        /// The log's own id: a cursor, monotonic over the whole table.
        id: i64,
        /// Where this sits in the session's own index, when it has one.
        index: i64,
        session: Option<String>,
        kind: String,
        payload: serde_json::Value,
        /// Milliseconds since the epoch, as the log wrote it.
        at: i64,
    },
}

impl Event {
    /// Whether this event carries the content of the session it names.
    ///
    /// # Invariant
    ///
    /// Body events are what a window draws of a conversation: response parts,
    /// calls and their output, log and record rows. Everything else is state,
    /// which every connection receives because the list is drawn from it. A
    /// control row names no session, so it reaches every connection. A server
    /// forwards a body event only to connections watching its session. See
    /// [`ClientMessage::Watch`].
    pub fn is_body(&self) -> bool {
        matches!(
            self,
            Event::Response(_)
                | Event::ToolCall(_)
                | Event::ToolAnswer(_)
                | Event::Log { .. }
                | Event::Record { .. }
        )
    }

    /// The session this event is about, when it is about one.
    ///
    /// # Invariant
    ///
    /// Two kinds name no session -- a command and its answer, and the facts that
    /// belong to the whole server (the session list, a quota reading).
    /// Everything that belongs to a conversation says which, so a reader can tell
    /// one conversation's lines from another's without knowing the event's shape.
    pub fn session(&self) -> Option<&str> {
        match self {
            Event::Response(e) => Some(e.session.as_str()),
            Event::ToolCall(e) => Some(e.session.as_str()),
            Event::ToolAnswer(e) => Some(e.session.as_str()),
            Event::Status { session, .. } => Some(session.as_str()),
            Event::Usage(e) => Some(e.session.as_str()),
            Event::Record { session, .. } => session.as_deref(),
            Event::Log { session, .. } => session.as_deref(),
            Event::Session { session } => Some(session.name.as_str()),
            Event::SessionGone { name } => Some(name.as_str()),
            Event::OutlineMark { session, .. } => Some(session.as_str()),
            Event::Transcript { session, .. } => Some(session.as_str()),
            Event::Cmd { .. }
            | Event::CmdResult { .. }
            | Event::MarkPath { .. }
            | Event::Models { .. }
            | Event::Remotes { .. }
            | Event::Commands { .. } => None,
            Event::Quota(_) => None,
        }
    }

    /// The name a `subscribe <name> <pattern>` pattern is matched against.
    ///
    /// # Invariant
    ///
    /// A log row is named by its own `kind`, every other event by its variant:
    /// that is the whole vocabulary a pattern can spell. It is not a second
    /// dispatch table -- a new row kind needs no entry here, which is the same
    /// reason [`Event::Record`] carries its kind as data.
    pub fn name(&self) -> &str {
        match self {
            Event::Record { kind, .. } => kind.as_str(),
            Event::Cmd { .. } => "cmd",
            Event::CmdResult { .. } => "cmd_result",
            Event::Response(_) => "response",
            Event::ToolCall(_) => "tool_call",
            Event::ToolAnswer(_) => "tool_answer",
            Event::Session { .. } => "session",
            Event::SessionGone { .. } => "session_gone",
            Event::OutlineMark { .. } => "outline_mark",
            Event::MarkPath { .. } => "mark_path",
            Event::Transcript { .. } => "transcript",
            Event::Models { .. } => "models",
            Event::Remotes { .. } => "remotes",
            Event::Commands { .. } => "commands",
            Event::Status { .. } => "status",
            Event::Log { .. } => "log",
            Event::Usage(_) => "usage",
            Event::Quota(_) => "quota",
        }
    }
}

/// SPEC's `active_quota` rows: what one of the recently asked providers still
/// allows.
///
/// # Invariant
///
/// Every figure is optional and absent means "this provider did not report it":
/// a month's share is not the same fact as a wallet balance, and a zero would
/// claim the allowance was spent. `request` is what orders the rows, and it is the
/// provider's last request, never when a reading arrived. See
/// `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Quota {
    /// Roster provider id, e.g. `deepseek-official`.
    pub provider: String,
    /// The ordinal of the last request this server sent to this provider, counted
    /// over the life of the run.
    ///
    /// # Invariant
    ///
    /// It orders the rows and nothing else: SPEC draws the few providers asked most
    /// recently, and "most recent" is a comparison of these numbers -- never of when
    /// an answer came back, because a slow reader that answered last was not asked
    /// last.
    pub request: u64,
    /// Shares left of the three windows SPEC names, as percentages.
    pub month_percent: Option<f64>,
    pub week_percent: Option<f64>,
    pub five_hour_percent: Option<f64>,
    /// Each window's reset in the reader's ISO 8601 spelling. A provider with no stated reset keeps `None`.
    pub month_resets_at: Option<String>,
    pub week_resets_at: Option<String>,
    pub five_hour_resets_at: Option<String>,
    /// An allowance reported without a ceiling: a credit count, not a share.
    pub credit: Option<f64>,
    /// A wallet balance.
    pub money: Option<f64>,
    /// The symbol `money` is in: `¥` or `$`.
    pub currency: String,
    /// Why there is no reading, or what the provider flagged, in its own words.
    pub note: Option<String>,
}

/// One request, as the provider's own numbers and this server's clock measured it.
///
/// # Invariant
///
/// Sent per completed step, not per turn: a title that says "latest" has to be the
/// last measurement, and a delta keeps the list from being republished every step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageEvent {
    pub session: String,
    #[serde(flatten)]
    pub usage: Usage,
}

/// What one request measured, without saying which session made it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Visible input tokens; 0 is never measured. This is the mask-mode context budget.
    pub context_tokens: u64,
    /// Complete tape positions including masked spans, when the provider reports them.
    pub tape_tokens: Option<u64>,
    /// What of the complete tape the provider served from its prefix cache.
    /// `None` is unreported.
    pub cached_tokens: Option<u64>,
    /// Output tokens per second over the stream, when the request produced any.
    pub tps: Option<f64>,
    /// Time from the request to its first streamed token, in milliseconds.
    pub ttft_ms: Option<u64>,
}

/// Which sub-stream of an assistant response a chunk belongs to.
/// See `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponsePart {
    Reasoning,
    ToolCall,
    Output,
    /// A tool the provider ran itself, and the sources it cited.
    Activity,
    /// The operator's own words, replayed from the transcript.
    ///
    /// # Invariant
    ///
    /// Never live: a message this client sent was drawn from its own echo, and
    /// the reply's chunks are the model's. This part exists so a fill can put a
    /// message back in the window exactly as the echo that wrote it did -- the
    /// row is a row like any other, and a window that drops it drops the half of
    /// the conversation it was answering.
    Input,
    /// The harness's own words, injected into the transcript: a start card, a
    /// notice, or advice.
    ///
    /// # Invariant
    ///
    /// Its own part, not `Input`: the model reads the row as a user turn and only
    /// the reader has to see who wrote it. See `docs/notes/client-lib.md`.
    Inject,
}

/// The turn a read re-sends a stored row under, which no live turn can use.
///
/// # Invariant
///
/// Turns count from 1, so `0` tells a front-end this is a row asked for by name:
/// the block it opens stands beside a live stream, never inside it.
pub const REPLAY_TURN: u64 = 0;

/// The log row a `cancel` writes before it stops anything, naming who asked.
///
/// # Invariant
///
/// The row is the record and its publication the notice: a window that did not
/// ask learns the server is stopping from this row, and reads who asked from
/// `payload.by`. Nothing else carries that answer -- the asker's own result goes
/// to the asker's connection, and the status line states the fact, not the name.
/// See `docs/notes/server-commands.md`.
pub const SERVER_STOP: &str = "server_stop";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseEvent {
    pub session: String,
    /// Turns are numbered from 1 so the CLI can drop stale chunks after a
    /// cancel; a read uses `REPLAY_TURN`.
    pub turn: u64,
    /// Which request of that turn the part arrived in, from 0.
    ///
    /// # Invariant
    ///
    /// A turn makes one request per step, and a step answers with its own items, so
    /// this is what tells a turn's second answer from its first: the block a part
    /// belongs to is keyed by it, and two steps of one turn are two blocks.
    /// A read that cannot say leaves 0.
    pub step: u64,
    /// The provider's item this part belongs to, minted when the item was created.
    ///
    /// # Invariant
    ///
    /// A block is named from here, never from `(turn, step, part)`: those labels repeat
    /// -- a restart restarts the turn count -- so a reused slot hands a killed item's
    /// block the next item's text. Empty is a row that cannot say; a reader falls back.
    pub item_id: String,
    /// The transcript row this item is written as, reserved when it began.
    ///
    /// # Invariant
    ///
    /// The number is fixed before the first chunk is sent, so the block a part draws
    /// into is keyed by it: `item_id` is the provider's and repeats -- a reused id, or
    /// a restart that starts its turn count over -- while a row's number is never
    /// handed out twice. `0` is a part with no row reserved: a tool call's arguments,
    /// whose block is its call id.
    pub index: i64,
    pub part: ResponsePart,
    pub text: String,
    /// True on the final chunk for this part of this turn.
    pub done: bool,
    /// The call this part is streaming into, when it is a tool call.
    ///
    /// # Invariant
    ///
    /// A call streams under the id its result will carry, so a front-end draws one
    /// block for it from the first delta to the verdict, and the structured
    /// [`ToolCallEvent`] that follows fills the same block rather than a second one.
    pub call_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStream {
    Stdout,
    Stderr,
}

/// What a block is, and the words it introduces itself with.
///
/// # Invariant
///
/// The server says *what kind* of thing a row is and spells its text -- units,
/// verdicts and digits are knowledge only it has. It never says what that looks
/// like: the glyph and the colours are the front-end's, so restyling the window
/// is a change to one crate and nothing on the wire moves.
/// See `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub kind: HeadKind,
    /// The item's own name -- a tool's, for a call -- or empty when it has none.
    pub name: String,
    /// What the item is for, in the words it was asked in; empty when it says nothing.
    ///
    /// # Invariant
    ///
    /// A call carries at most one, and it is the model's own sentence: it is read
    /// on the name's row, right after the name, which is the only place a folded
    /// item can afford one line of prose. It is not a [`Field`]: an argument with
    /// no label of its own would be spelled a second time under a name the row
    /// already said.
    pub description: String,
    /// The item's arguments, each with the label it is read under.
    ///
    /// # Invariant
    ///
    /// One list, sent once: which fields summarise the item is `Field::summary`,
    /// named by the schema in `docs/notes/protocol-message.md` and filled in by
    /// whoever knows the tool. A front-end composes both rows from this, so
    /// expanding never asks the server again.
    pub fields: Vec<Field>,
}

/// One argument of an item, as its row reads it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// The argument's name, as SPEC spells it; empty for a value with no name.
    pub label: String,
    /// The value, already spelled: the server owns units and digits.
    pub value: String,
    /// Whether SPEC puts it in the `abstract`, the folded row.
    pub summary: bool,
    /// The paths this value names, and where its own text draws them.
    ///
    /// # Invariant
    ///
    /// The server's: it owns every argument's type, so it alone says which part of a
    /// value is a path. A front-end links what is marked and scans nothing, so a path
    /// nobody declared is not a link and one declared is a link where it is drawn.
    pub marks: Vec<PathMark>,
}

/// One path a value's text draws, and where it sits in that text.
///
/// # Invariant
///
/// `start` and `end` are byte offsets into the value this mark belongs to, half-open,
/// covering the path as the value prints it -- a JSON value prints it escaped, and the
/// mark still covers the bytes drawn. `path` is the path itself in SPEC's spelling:
/// relative to the session's directory, or `remote://<machine>/<absolute>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PathMark {
    pub start: usize,
    pub end: usize,
    pub path: String,
}

impl Head {
    /// A head whose whole content is one value: a verdict, a duration.
    pub fn new(kind: HeadKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            name: String::new(),
            description: String::new(),
            fields: vec![Field {
                label: String::new(),
                value: text.into(),
                summary: true,
                marks: Vec::new(),
            }],
        }
    }

    /// A tool call: its name, what it is for, then the arguments the model gave it.
    pub fn call(
        name: impl Into<String>,
        description: impl Into<String>,
        fields: Vec<Field>,
    ) -> Self {
        Self {
            kind: HeadKind::Call,
            name: name.into(),
            description: description.into(),
            fields,
        }
    }

    /// A command: its name and JSON arguments, with message bodies kept as detail.
    ///
    /// # Invariant
    ///
    /// One constructor for session and non-session commands, so their summary fields
    /// cannot drift. No command-line flag spelling is introduced here.
    pub fn command(name: impl Into<String>, args: &Args) -> Self {
        Self {
            kind: HeadKind::Cmd,
            name: name.into(),
            description: String::new(),
            fields: args
                .iter()
                .map(|(label, value)| Field {
                    label: label.clone(),
                    value: match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    },
                    summary: label != "message",
                    marks: Vec::new(),
                })
                .collect(),
        }
    }

    /// The open item's first row: the name and, after it, what the item is for.
    ///
    /// # Invariant
    ///
    /// The separator is spelled once, here, so a front-end printing this row joins
    /// nothing itself. An item with no description is its name alone -- never a
    /// trailing mark.
    fn title(&self) -> String {
        match self.description.is_empty() {
            true => self.name.clone(),
            false => format!("{}\u{b7}{}", self.name, self.description),
        }
    }

    /// The folded row: SPEC's `toolcall{tool_name·[*summary_args]·description}`.
    ///
    /// # Invariant
    ///
    /// Every part is joined by the one mark, in SPEC's order: the name, then the values
    /// marked `summary`, then what the call is for. A value is read bare -- the name it
    /// is read under is the open item's own row, and a one-row summary has no room to
    /// say it twice -- and an empty part is no part, so no mark is left stranded.
    pub fn summary(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.name.is_empty() {
            parts.push(self.name.as_str());
        }
        parts.extend(
            self.fields
                .iter()
                .filter(|field| field.summary)
                .map(|field| field.value.as_str())
                .filter(|value| !value.is_empty()),
        );
        if !self.description.is_empty() {
            parts.push(self.description.as_str());
        }
        parts.join("\u{b7}")
    }

    /// The paths [`Self::summary`] prints, placed in that text.
    ///
    /// # Invariant
    ///
    /// The ranges are byte offsets into `summary()`'s own text, so a folded row links
    /// what it draws: the walk is the composition's, field by field, and the separator
    /// is the one byte it joins them with. A summary field's mark is a range in the
    /// field's value, which is what the row shows.
    pub fn summary_marks(&self) -> Vec<PathMark> {
        let mut marks: Vec<PathMark> = Vec::new();
        let mut at = 0usize;
        let mut parts = 0usize;
        let field = |one: &Field, at: usize, marks: &mut Vec<PathMark>| {
            marks.extend(one.marks.iter().map(|mark| PathMark {
                start: at + mark.start,
                end: at + mark.end,
                path: mark.path.clone(),
            }));
        };
        if !self.name.is_empty() {
            at += self.name.len();
            parts += 1;
        }
        for one in self.fields.iter().filter(|field| field.summary) {
            if one.value.is_empty() {
                continue;
            }
            if parts != 0 {
                at += "\u{b7}".len();
            }
            field(one, at, &mut marks);
            at += one.value.len();
            parts += 1;
        }
        marks
    }

    /// The open item: the title, then one row per argument.
    pub fn detail(&self) -> String {
        let mut rows: Vec<String> = Vec::new();
        if !self.name.is_empty() {
            rows.push(self.title());
        }
        rows.extend(self.fields.iter().map(spelled));
        rows.join("\n")
    }
}

/// One field as a row says it: `name=build`, or a bare value.
fn spelled(field: &Field) -> String {
    match field.label.is_empty() {
        true => field.value.clone(),
        false => format!("{}={}", field.label, field.value),
    }
}

/// One duration, one spelling: `820ms`, or `1.2s` past a second.
///
/// # Invariant
///
/// The server spells a finished call's duration with this, and a front-end spells
/// the clock of a running one with the same function: the number a call shows while
/// it runs and the number it ends on are one shape, so the verdict cannot reflow the
/// row it lands on. See `docs/notes/protocol-message.md`.
pub fn spent(millis: u64) -> String {
    match millis {
        0..1000 => format!("{millis}ms"),
        _ => format!("{:.1}s", millis as f64 / 1000.0),
    }
}

/// The call-id prefix that joins a session command to its result.
pub const COMMAND_CALL_PREFIX: &str = "cmd:";

/// Which kind of row a [`Head`] introduces, in SPEC's vocabulary.
///
/// # Invariant
///
/// A closed set the server names and the front-end maps to one look: an unknown
/// kind is not possible without a protocol change, which is what keeps "what
/// exists" and "how it is drawn" from drifting apart in two crates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadKind {
    /// A tool the model asked for.
    #[default]
    Call,
    /// A tool that finished and worked.
    Ok,
    /// A tool that finished and failed.
    Failed,
    /// The model's own reasoning, shown as its first and last line.
    Reasoning,
    /// The answer.
    Output,
    /// A command this session ran.
    Cmd,
    /// Something that went wrong.
    Error,
}

/// One tool the model asked for, as the row it is read on.
///
/// # Invariant
///
/// `call_id` is the id every one of its [`ToolAnswerEvent`]s carries, published
/// before the tool runs: that id is how a front-end joins a call to its result.
/// See `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallEvent {
    pub session: String,
    pub call_id: String,
    /// The transcript row this call is written as: its index in the session's table, the same number a refill answers with.
    /// # Invariant
    ///
    /// The row is written before the event is published, so the call, its output
    /// and the answer are one ordering -- the table's -- and a front-end files the
    /// block by this number and no other.
    pub index: i64,
    /// The call's arguments, each marked with whether SPEC's `abstract` shows it.
    pub head: Head,
    /// When the tool started, in milliseconds since the epoch: `0` when the row
    /// that published it kept no start.
    ///
    /// # Invariant
    ///
    /// The start is the server's, because the server is the only one that measured
    /// the call: a front-end counts *from* it, so the time a running call shows is
    /// the same number in every window, and a window opened mid-run counts from the
    /// beginning rather than from its own arrival. The verdict's own duration
    /// remains the server's spelling of the same measurement.
    pub started_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolAnswerEvent {
    pub session: String,
    pub call_id: String,
    /// The transcript row this output is written as; `0` while only a stream of
    /// chunks is arriving and no row holds it yet.
    pub index: i64,
    pub tool: String,
    pub stream: ToolStream,
    pub text: String,
    pub done: bool,
    /// How the call ended, on the chunk that ends it: `None` while it runs.
    ///
    /// # Invariant
    ///
    /// Only the final chunk carries it: a stream that ended is the only place a
    /// result exists. The time is spelled here because the server measured it.
    pub head: Option<Head>,
    /// The paths the result's own text draws, where it draws them.
    ///
    /// # Invariant
    ///
    /// Byte offsets into this result's text -- the same text this event carries -- read
    /// from the command's published return shape: a result is one text and carries no
    /// fields, so its marks ride here. Empty on every chunk but the final one.
    #[serde(default)]
    pub links: Vec<PathMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    /// The turn is waiting for a tool call to answer.
    Wait,
    Error,
}

/// How a turn ended: what the status alone cannot say.
///
/// # Invariant
///
/// `Done` and `Failed` are a turn the agent finished, and `Cancelled` is a turn
/// somebody stopped -- a `cancel`, an `interrupt_session`, or the window that
/// owned the server leaving. A front-end tells the operator about the first two
/// and says nothing about the third: a stop it asked for needs no announcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// The server's own row id for this session.
    ///
    /// # Invariant
    ///
    /// The key its stored rows carry, so a client that keeps the server's tables can
    /// file a transcript under the same `session_id` the server did -- one state,
    /// two databases. It is required in protocol 7.
    pub id: i64,
    pub name: String,
    pub status: SessionStatus,
    pub created_at: i64,
    pub updated_at: i64,
    /// When its last turn ended, in the server's own milliseconds; `None` is a
    /// session that has not finished one.
    ///
    /// # Invariant
    ///
    /// This is the key the session list is ordered by, and it is published so a
    /// client can put a changed row back where it belongs without asking for the
    /// list again. A session that never finished a turn stands at `created_at`,
    /// which every client already has.
    pub ended_at: Option<i64>,
    pub messages: u64,
    /// The index of its last stored row, or 0 for an empty transcript.
    ///
    /// # Invariant
    ///
    /// The sync stamp. A client that drew every row up to this number is in sync
    /// with this session; one that is behind it fetches the rest lazily. It is
    /// the same number `Event::Transcript` publishes, read from the same table,
    /// so a reader that compares them is comparing one fact with itself.
    pub transcript: i64,
    /// Its own shell's directory: a value completed for it is read from where a
    /// tool reads. Never the server's.
    pub cwd: String,
    /// The last measurement, so a window attached now draws it without a turn.
    pub usage: Usage,
    /// SPEC's `SessionConfig` as this session states it.
    ///
    /// # Invariant
    ///
    /// The server resolves the same row and live tuning as the fields below, so a
    /// client can make the selected session's complete configuration sticky without
    /// guessing which flattened fields belong to which nested object.
    pub config: serde_json::Value,
    /// The model a turn here would spend on, `provider/model_name`; `None` is a
    /// server that does not know what it would send.
    pub model: Option<String>,
    /// Reasoning level in force, in the roster's spelling; `None` is a model that
    /// publishes no level.
    pub thinking_effort: Option<String>,
    /// The share of the window a context notice is sent at, when this session has one.
    pub context_limit: Option<u8>,
    /// The worktree this session was born in, when it has one and it has been read.
    pub worktree: Option<Worktree>,
    /// The remote this session's shells run on; `None` is this machine.
    ///
    /// # Invariant
    ///
    /// Published so a front-end can complete a value that belongs to that machine
    /// without the operator repeating `--remote`: the session already says it.
    pub remote: Option<String>,
    /// SPEC's `SessionConfig.dream`: whether this session considers dreaming near cache expiry.
    pub dream: bool,
    /// The cache tier every request sends; `None` is the shortest the model declares.
    pub cache_tier: Option<String>,
    /// SPEC's `Mode`: `all` may change the workspace, `read` only reads it, and `chat` refuses every tool.
    pub mode: Option<String>,
    /// SPEC's `LiveCompact` as this session states it; every `None` follows `[agent]`.
    pub live_compact: Option<LiveCompactState>,
    /// SPEC's Goal state, when this session holds one; `None` is no standing instruction.
    ///
    /// # Invariant
    ///
    /// A field and not only a column of `state`: a window draws the goal next to the model
    /// and the mode, and a reader that had to look for a row named `goal` in a map of the
    /// session's columns would be guessing which of them matter.
    pub goal: Option<String>,
    /// Every column of the session's own row, by its column name.
    ///
    /// # Invariant
    ///
    /// The table's own column list is the source, so a column a migration adds is
    /// published without another edit here: a reader draws what it is given, and a
    /// field nobody remembers to hand-copy is the one that goes missing.
    pub state: std::collections::BTreeMap<String, serde_json::Value>,
}

/// SPEC's `LiveCompact` as a session states it.
///
/// # Invariant
///
/// Each field is what the session said, never what the home's `[agent]` resolves to
/// for it: a reader cannot tell from a resolved number what a session never chose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveCompactState {
    pub enabled: Option<bool>,
    pub interval_tokens: Option<u64>,
    /// SPEC's `mode`, `cut` or `mask`.
    pub mode: Option<String>,
}

/// What a session's own worktree holds, as the repository it was made in sees it.
///
/// # Invariant
///
/// Two facts about the main line, not about the directory: `merged` is every commit of
/// its branch being reachable from the branch the first worktree has out; `changed` is
/// anything that line does not have -- those commits, or work never committed. Behind
/// only is merged and unchanged: deleting it loses nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub name: String,
    pub merged: bool,
    pub changed: bool,
}

/// One model a request could run on here.
///
/// # Invariant
///
/// A name and nothing else. What a model *takes* -- its reasoning levels, its
/// cache tiers -- is published by the argument that takes it, as
/// [`ArgSpec::accepts`], because that is the value the server would accept and
/// the roster's table is only how it works it out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    /// `provider/model_name`, as `--model` spells it.
    pub model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// A sticky command argument; client-side only, never on the wire.
/// See `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CmdArg {
    pub name: String,
    pub value: String,
}

// Command catalog, published by the server and consumed by the CLI completer

/// How a session-list click means to change the selection.
///
/// # Invariant
///
/// The gesture is the vocabulary every front-end shares: a front-end names what
/// the pointer did, and the client owns the anchor, the visible span and what the
/// shown set becomes, so two front-ends cannot select differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectGesture {
    /// A plain click: this session alone becomes the selection.
    Plain,
    /// A modifier click: add or remove this one session, touching no other.
    Toggle,
    /// A range click: every visible session row from the anchor through this one.
    Range,
}

/// An operation a client asks for: the gestures a window offers, beside the
/// commands it types.
///
/// # Invariant
///
/// These are API, not commands: a window asks for "make this session sticky",
/// never for a command line to spell. The client answers the three that are its
/// own state, and the server answers the one that is not -- and both answer
/// them the same way the matching command does, so there is one behavior per
/// gesture. See `docs/notes/protocol-message.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    /// Make a session the sticky one.
    StickySession { session: String },
    /// Show or hide a session's window.
    ///
    /// # Invariant
    ///
    /// `solo` is the plain click on a name: the session becomes the one shown and
    /// every other window closes, the way a list selects. `false` touches only
    /// this session's window, which is what Shift+click and the typed command do.
    RenderSession {
        session: String,
        show: bool,
        solo: bool,
    },
    /// A click on a session row whose selection meaning the client resolves.
    ///
    /// # Invariant
    ///
    /// `visible` is the session rows the list draws at click time, in that order:
    /// group rows name no session and a row inside a collapsed group is not on
    /// screen, so neither is in it. The client keeps the anchor a range spans
    /// from and the shown set, so the front-end carries no selection state of
    /// its own. See `docs/notes/desktop-main.md`.
    SelectSession {
        session: String,
        gesture: SelectGesture,
        visible: Vec<String>,
    },
    /// Delete a session, its shells and its transcript.
    DeleteSession { session: String },
    /// Place one session's events at a transcript row: the click on an outline node.
    ///
    /// # Invariant
    ///
    /// The client owns the interval: the row is fetched like any other page, and the
    /// front-end is told to place it only once the run holds it. The server never
    /// sees this gesture.
    JumpToNode { session: String, index: i64 },
    /// State one outline node's key mark, server state shared by every client.
    ///
    /// # Invariant
    ///
    /// The mark is a row of `outline_marks`, stated by the `set_outline_mark`
    /// command: every client of the server sees the same marks, and a mark outlives
    /// a connection because the row it names is append-only.
    MarkNode {
        session: String,
        index: i64,
        marked: bool,
    },
    /// Mark or unmark one path: drawn in the list's bottom section, with every
    /// session under it, never archived.
    MarkPath { path: String, marked: bool },
    /// Fold or unfold the outline column of the shown windows.
    ToggleOutline,
}

/// One outline node: a turn's final answer, as a window draws it.
///
/// # Invariant
///
/// `index` is the transcript row of the answer and the node's identity; `label` is
/// the answer's first line. `marked` is the server's key mark for that row, so
/// every client draws the same key nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineNode {
    pub turn: i64,
    pub index: i64,
    pub label: String,
    pub marked: bool,
}

impl Operation {
    /// The command an operation asks the server for, when it asks for one.
    ///
    /// # Invariant
    ///
    /// `None` for the three that are the client's own state: the server cannot
    /// change a caller's window, and saying "unknown" would hide a request
    /// that is right there.
    pub fn as_command(&self) -> Option<(&'static str, Args)> {
        match self {
            Operation::DeleteSession { session } => {
                let mut args = Args::new();
                // `del_session` takes a path; a sticky entry keys on the kind.
                args.insert("path".to_string(), session.clone());
                Some(("del_session", args))
            }
            Operation::MarkNode {
                session,
                index,
                marked,
            } => {
                let mut args = Args::new();
                args.insert("session".to_string(), session.clone());
                args.insert("index".to_string(), serde_json::json!(index));
                args.insert("marked".to_string(), serde_json::json!(marked));
                Some(("set_outline_mark", args))
            }
            Operation::MarkPath { path, marked } => {
                let mut args = Args::new();
                args.insert("path".to_string(), path.clone());
                args.insert("marked".to_string(), serde_json::json!(marked));
                Some(("mark_path", args))
            }
            Operation::StickySession { .. }
            | Operation::RenderSession { .. }
            | Operation::SelectSession { .. }
            | Operation::JumpToNode { .. }
            | Operation::ToggleOutline => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandSpec {
    pub name: String,
    pub description: String,
    pub args: Vec<ArgSpec>,
    /// Who runs it. Published by the server, so no front-end keeps a list.
    pub target: CommandTarget,
    /// The skill whose function this row is: a front-end fills `Cmd.skill` from it.
    pub skill: Option<String>,
}

/// The lines `set_render --block_size` offers, in the order it lists them.
///
/// # Invariant
///
/// Any number is accepted; this is the set worth offering, not the set allowed.
pub const BLOCK_SIZES: &[&str] = &["0", "1", "2", "3", "5"];

/// SPEC's starting margin: the columns a box leaves to its pane on each side.
pub const DEFAULT_BOX_EDGE: usize = 2;

/// The widths `set_render --box_edge` offers: how much of a window's width each
/// side of a box gives back to the pane.
pub const BOX_EDGES: &[&str] = &["2", "0", "1", "3"];

/// SPEC's starting outline width: the columns each shown window gives the outline.
pub const DEFAULT_OUTLINE_WIDTH: usize = 24;

/// The widths `set_render --outline_width` offers: `0` folds the outline away.
pub const OUTLINE_WIDTHS: &[&str] = &["24", "0", "16", "32"];

/// The values `set_render_session --show` takes.
pub const SHOW_VALUES: &[&str] = &["true", "false"];

/// The value that names none of something, where omitting would inherit one.
///
/// # Invariant
///
/// One spelling for every argument that has an "off": `--remote none` is this
/// machine, `--cache_tier none` is no tier at all. Absence means something else
/// everywhere -- the session keeps what it had -- so "none" is a statement and
/// never a default.
pub const NONE_VALUE: &str = "none";

/// The `SessionInfo.goal` word for a goal the server keeps continuing.
///
/// # Invariant
///
/// One spelling: the server writes it, and a client that reads `SessionInfo.goal` compares
/// this word rather than repeating it. `paused` is the other state, and `None` is no goal.
pub const GOAL_RUNNING: &str = "running";

/// The `--thinking` value that names no level: the level a model uses by itself.
///
/// # Invariant
///
/// One spelling: the completion offers it and `set_session` reads it, and no
/// roster publishes it as a level of its own.
pub const THINKING_DEFAULT: &str = "default";

/// Where a command runs.
///
/// # Invariant
///
/// Every front-end dispatches on this, never on a name: a command added by a
/// script is runnable the moment the greeting names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandTarget {
    /// The server runs it in-process.
    #[default]
    Server,
    /// A script registered with the server runs it, on the server's behalf.
    ServerScript,
    /// The client runs it against its own state; it never reaches the server.
    Client,
}

/// The JSON Schema of `set_client_session --config`, SPEC's `ClientSessionConfig`.
fn client_session_config_schema() -> serde_json::Value {
    let field = |description: &str| {
        serde_json::json!({
            "type": "boolean",
            "description": description,
        })
    };
    serde_json::json!({
        "type": "object",
        "properties": {
            "client": field("Whether this session belongs to this client. Only a session that does announces its turn end."),
            "show": field("Whether this session is drawn beside the list."),
        },
        "additionalProperties": false,
    })
}

/// The commands a client runs against its own state, published like any other.
///
/// # Invariant
///
/// No front-end dispatches on this list: each reads the `target` of what the
/// server sent. It lives here because the greeting is the contract, so a test
/// anywhere can stand in for a server by handing it over.
pub fn client_commands() -> Vec<CommandSpec> {
    [
        (
            "set_sticky",
            "Set one sticky entry, applied to every later command that declares its type.",
            vec![
                spec_arg(
                    "type",
                    "Argument type -- the kind a published argument declares, e.g. \
                     `session`. The catalog's kinds are the only entries there are.",
                    true,
                    None,
                    Some("name"),
                    CompletionSource::Arguments,
                ),
                spec_arg(
                    "value",
                    "Value to apply when the argument is omitted. Completes the way an \
                     argument of this type does.",
                    true,
                    None,
                    Some("value"),
                    CompletionSource::OfNamedArgument,
                ),
            ],
        ),
        (
            "del_sticky",
            "Remove a sticky argument.",
            vec![spec_arg(
                "type",
                "Argument type to remove, e.g. `session`.",
                true,
                None,
                Some("name"),
                CompletionSource::StickyArguments,
            )],
        ),
        (
            "set_render",
            "How the events are drawn; with no argument, the settings it has.",
            vec![
                spec_arg(
                    "block_size",
                    "`0` caps nothing. Otherwise a non-answer block shows at most this \
                     many wrapped rows and keeps the newest of them, so a long stream \
                     scrolls inside its own block instead of pushing other blocks away.",
                    false,
                    None,
                    Some("lines"),
                    CompletionSource::Static(BLOCK_SIZES.iter().map(|m| m.to_string()).collect()),
                ),
                spec_arg(
                    "box_edge",
                    "Columns an opened item leaves to its window on the left and on the \
                     right: a wheel over that margin scrolls the window, and one over the \
                     box scrolls the box. `0` draws the box edge to edge.",
                    false,
                    None,
                    Some("columns"),
                    CompletionSource::Static(BOX_EDGES.iter().map(|m| m.to_string()).collect()),
                ),
                spec_arg(
                    "outline_width",
                    "Columns each shown window gives its history outline on the right: \
                     the turn nodes and the key nodes above them. `0` folds the outline \
                     away; the events keep the whole width.",
                    false,
                    None,
                    Some("columns"),
                    CompletionSource::Static(OUTLINE_WIDTHS.iter().map(|m| m.to_string()).collect()),
                ),
            ],
        ),
        (
            "set_client_session",
            "Whether one session belongs to this client, and whether it is shown beside the list. Only a session that belongs to this client announces its turn end.",
            vec![
                spec_arg(
                    "config",
                    "The session's client settings as SPEC's ClientSessionConfig, one JSON object: client (whether this session belongs to this client) and show (whether it is drawn beside the list). Both default to true for a session created in the client and false otherwise; fields left out keep what they are.",
                    false,
                    Some("config"),
                    Some("json"),
                    CompletionSource::None,
                )
                .with_schema(client_session_config_schema())
                .updating()
                .typed_as("ClientSessionConfig"),
                spec_arg(
                    "session",
                    "The session whose client settings this changes.",
                    true,
                    Some("session"),
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        ),
        (
            "set_render_session",
            "Whether one session is shown beside the list.",
            vec![
                spec_arg(
                    "show",
                    "`true` gives the session a header and its events beside the list; \
                     `false` leaves it as a name in the list.",
                    true,
                    None,
                    Some("true|false"),
                    CompletionSource::Static(SHOW_VALUES.iter().map(|m| m.to_string()).collect()),
                ),
                spec_arg(
                    "session",
                    "The session whose window this shows or hides.",
                    true,
                    Some("session"),
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        ),
        (
            "jump_to",
            "Place one session's events at a transcript row, the answer at the top of the pane. The row is fetched like any other page; scrolling away and the go-to-bottom button work as usual.",
            vec![
                spec_arg(
                    "session",
                    "The session whose events this places.",
                    true,
                    Some("session"),
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                spec_arg(
                    "index",
                    "The transcript row to place at the top of the pane.",
                    true,
                    None,
                    Some("row"),
                    CompletionSource::None,
                )
                .typed_as("int"),
            ],
        ),
        (
            "connect_server",
            "Point this client at a server, and remember it for later commands.",
            vec![
                spec_arg(
                    "ip",
                    "Where the server is; localhost when omitted.",
                    false,
                    None,
                    Some("ip"),
                    CompletionSource::None,
                ),
                spec_arg(
                    "port",
                    "The UDP port it listens on.",
                    true,
                    None,
                    Some("port"),
                    CompletionSource::None,
                ),
            ],
        ),
        (
            "serve",
            "Run a server for this home in this process, in the foreground.",
            vec![
                spec_arg(
                    "port",
                    "The UDP port to listen on, on localhost.",
                    true,
                    None,
                    Some("port"),
                    CompletionSource::None,
                ),
                spec_arg(
                    "home",
                    "The harness home to serve; this client's own home when omitted.",
                    false,
                    None,
                    Some("path"),
                    CompletionSource::Paths,
                ),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, description, args)| CommandSpec {
        skill: None,
        name: name.into(),
        description: description.into(),
        args,
        target: CommandTarget::Client,
    })
    .collect()
}

/// The type an argument takes when its row does not say: a word.
fn string_type() -> String {
    "str".to_string()
}

/// One argument of a published command.
fn spec_arg(
    name: &str,
    description: &str,
    required: bool,
    kind: Option<&str>,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> ArgSpec {
    ArgSpec {
        type_of: string_type(),
        name: name.into(),
        description: description.into(),
        required,
        kind: kind.map(str::to_string),
        value_hint: value_hint.map(str::to_string),
        completions,
        accepts: None,
        sticky_to: None,
        schema: None,
        update: false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArgSpec {
    /// The published type for this argument, e.g. `optional[path]` or coercible `any`.
    ///
    /// # Invariant
    ///
    /// The wire spelling, never its JSON image: `crate::argtype` is the one table that
    /// maps one to the other, so the schema a model reads, the value a typed line
    /// becomes and the check a call is held to cannot disagree. `any` is the published
    /// type of a string-only argument the server coerces before validation.
    #[serde(rename = "type")]
    pub type_of: String,
    /// Name without leading dashes, e.g. `message`. The binding key on the wire.
    ///
    /// # Invariant
    ///
    /// Free to change, and it does: `set_session --name <session>` and
    /// `get_trajectory --session <session>` bind different names to one idea.
    /// What a sticky entry keys on is `kind`, never this.
    pub name: String,
    pub description: String,
    pub required: bool,
    /// Shown as the value placeholder during completion.
    pub value_hint: Option<String>,
    /// The argument's type: the sticky entry that fills it.
    ///
    /// # Invariant
    ///
    /// SPEC's `<session>`, `<model>` and so on. Two arguments of one kind share
    /// one sticky entry wherever they appear, whatever their names spell; the
    /// kinds the published catalog declares are the only sticky entries there
    /// are, and an argument with no kind never fills from `Sticky`.
    pub kind: Option<String>,
    /// Where the CLI should source completion candidates.
    ///
    /// # Invariant
    ///
    /// This is what is *worth offering*, never what is allowed: `--ctx_limit`
    /// offers ten percentages and accepts any of a hundred. When the set is
    /// closed, [`Self::accepts`] says so and this is [`CompletionSource::None`],
    /// so there is one list per argument and not two that can disagree.
    pub completions: CompletionSource,
    /// The values this argument accepts, when the set is closed; `None` when any
    /// value is accepted.
    ///
    /// # Invariant
    ///
    /// Exactly what the command will not refuse -- the server's own validation is
    /// the source of these values, so a client can answer "is this value taken?"
    /// from the published catalog alone, and no front-end derives it from the
    /// roster a second time.
    pub accepts: Option<Accepts>,
    /// SPEC's `(sticky to <kind>)`: this argument's entry is forgotten when that
    /// one changes.
    ///
    /// # Invariant
    ///
    /// The dependency is data, published with the argument: a value that belongs
    /// to a model or a machine is not carried to the next one, and the reader that
    /// keeps the entries applies the rule without knowing a single name. A
    /// follower of a kind that never changes is never forgotten.
    pub sticky_to: Option<String>,
    /// A structured value's shape: the JSON Schema of that object.
    ///
    /// # Invariant
    ///
    /// One document, read by both paths: the completion inside the object and the
    /// fill that stands a sticky entry in for the leaves the line left open.
    pub schema: Option<serde_json::Value>,
    /// SPEC's `T{..}`: a struct update, not a value of the type.
    ///
    /// # Invariant
    ///
    /// An update is never filled from a sticky entry: it says what changes, and a
    /// fill would turn "change one field" into "restate the whole config". What it
    /// stated is written back instead. See `docs/notes/tui-state.md`.
    pub update: bool,
}

impl ArgSpec {
    /// Names the structured (JSON object) shape this argument's value takes.
    pub fn with_schema(mut self, schema: serde_json::Value) -> Self {
        self.schema = Some(schema);
        self
    }

    /// Marks this argument as SPEC's `T{..}`: a delta, not a whole value.
    pub fn updating(mut self) -> Self {
        self.update = true;
        self
    }

    /// Spells the SPEC type this argument holds, for a line's text-to-value read.
    pub fn typed_as(mut self, type_of: &str) -> Self {
        self.type_of = type_of.to_string();
        self
    }

    pub fn following(mut self, kind: &str) -> Self {
        self.sticky_to = Some(kind.to_string());
        self
    }

    /// Narrows what the argument accepts, and leaves offering to that same list.
    ///
    /// # Invariant
    ///
    /// One list per argument: a closed set is published as `accepts`, and the
    /// completion source it would otherwise have had becomes `None`, so no two
    /// lists of one argument can disagree about a value.
    pub fn accepting(mut self, accepts: Accepts) -> Self {
        self.accepts = Some(accepts);
        self.completions = CompletionSource::None;
        self
    }

    /// The same, from a read that may state nothing.
    ///
    /// # Invariant
    ///
    /// A read with no answer leaves the argument unconstrained: "nothing states a
    /// set" must not be published as "the set is empty".
    pub fn accepting_when(mut self, read: impl FnOnce() -> Option<Accepts>) -> Self {
        match read() {
            Some(accepts) => {
                self.accepts = Some(accepts);
                self.completions = CompletionSource::None;
            }
            None => {}
        }
        self
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionSource {
    /// No completion; the value is free-form.
    #[default]
    None,
    /// Complete against the live session list.
    Sessions,
    /// Complete against a fixed set.
    Static(Vec<String>),
    /// Complete against every argument name; for values that *are* a name.
    /// See `docs/notes/protocol-message.md`.
    Arguments,
    /// Complete against a directory of the session the line names.
    /// See `docs/notes/protocol-message.md`.
    Paths,
    /// Complete this value the way the argument named by `--name` would be.
    /// See `docs/notes/protocol-message.md`.
    OfNamedArgument,
    /// Complete against the client's sticky argument names.
    ///
    /// # Invariant
    ///
    /// Client state stays client-side: the server names the source, the client
    /// fills it in, so publishing a client command needs no knowledge of it.
    StickyArguments,
    /// Complete against the models this server could send a request on.
    Models,
    /// Complete against the machines this server knows as remotes.
    ///
    /// # Invariant
    ///
    /// A machine is named, not addressed: what a reader completes is a name from the
    /// operator's `[remotes]`, and the address behind it stays on this side.
    Remotes,
    /// Complete against the skills the line's session can open.
    ///
    /// # Invariant
    ///
    /// The names are read where the server reads them -- the session's own
    /// `.agents/skills`, the home's `skills/` and the machine's -- so what a
    /// reader completes is what can be opened there.
    Skills,
}

/// The values an argument accepts, when the set is closed.
///
/// # Invariant
///
/// One reading, two shapes: a value is accepted when it is in one of these lists.
/// An argument with no [`Accepts`] accepts any value -- the absence is "the
/// command looks at nothing", never "it accepts nothing", which is stated by an
/// empty list instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accepts {
    /// The same values whatever the line runs on.
    Same(Vec<String>),
    /// By model, because the roster says something different for each.
    ///
    /// # Invariant
    ///
    /// Keyed by `provider/model_name`. An absent model accepts any value -- the
    /// roster has no opinion, which is not the same as an empty list, which takes
    /// none. The model a line resolves to is the one it names, else its session's,
    /// else the server's: what the command would really run on.
    PerModel(BTreeMap<String, Vec<String>>),
}

impl Accepts {
    /// Every value any model would accept, for the case where the line names no
    /// model at all.
    pub fn union(&self) -> Vec<String> {
        match self {
            Accepts::Same(values) => values.clone(),
            Accepts::PerModel(table) => {
                let mut seen: Vec<String> = Vec::new();
                for value in table.values().flatten() {
                    if !seen.contains(value) {
                        seen.push(value.clone());
                    }
                }
                seen
            }
        }
    }

    /// Whether the value is one this accepts, for a line resolving to `model`.
    ///
    /// # Invariant
    ///
    /// `None` means the line named no model and none could be worked out, so the
    /// question cannot be answered: a value is not wrong because the reader could
    /// not tell which model would judge it.
    pub fn takes(&self, model: Option<&str>, value: &str) -> Option<bool> {
        match self {
            Accepts::Same(values) => Some(values.iter().any(|known| known == value)),
            Accepts::PerModel(table) => {
                let model = model?;
                Some(
                    table
                        .get(model)
                        .map(|values| values.iter().any(|known| known == value))
                        .unwrap_or(true),
                )
            }
        }
    }
}

// Encoding helpers

pub fn encode_client(msg: &ClientMessage) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(msg)
}

pub fn decode_client(bytes: &[u8]) -> Result<ClientMessage, serde_json::Error> {
    serde_json::from_slice(bytes)
}

pub fn encode_server(msg: &ServerMessage) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(msg)
}

/// Reads one exact protocol message; an unknown tag or shape is an error.
pub fn decode_server(bytes: &[u8]) -> Result<ServerMessage, serde_json::Error> {
    serde_json::from_slice(bytes)
}
