//! `gongga-client`: the client library and command surface.
//!
//! See `docs/notes/client-lib.md`.

pub mod catalog;
pub mod child;
pub mod clipboard;
pub mod commands;
pub mod complete;
pub mod document;
pub mod evolve;
pub mod frame;
pub mod json_command;
pub mod json_place;
pub mod json_text;
pub mod leaf;
pub mod link;
pub mod notice;
pub mod render_wire;
pub mod runtime;
pub mod server;
pub mod sticky_value;
pub mod store;
pub mod terminal_text;
pub mod tree;
pub mod used;
pub mod window_command;
pub mod window_index;
pub mod window_input;
pub mod window_refill;
pub mod window_roster;
pub mod window_select;
pub mod window_state;
pub mod window_sync;

pub use crate::catalog::Catalog;
pub use crate::complete::{
    Completer, Completion, CompletionSession, CompletionUpdate, Item, Offered, SharedCompleter,
    token_bounds,
};
pub use crate::server::{ensure, spawn, starts_here, stop};
pub use protocol;

use crate::store::{PendingRow, Store};
use crate::used::Used;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use clap::{CommandFactory, FromArgMatches, Parser};
use protocol::{
    ChannelConfig, ClientInfo, ClientMessage, Event, LogLevel, ResponseEvent, ResponsePart,
    SERVER_STOP, ServerMessage, SessionInfo, SessionStatus, ToolAnswerEvent, TurnOutcome,
    decode_server, encode_client,
};
use tokio::net::UdpSocket;

use crate::commands::{parse_args, render_args};
use crate::render_wire::PastRow;

const DEFAULT_SERVER: &str = "127.0.0.1:9700";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

// Where to connect. Not a doc comment: clap would fold it into the about line.
#[derive(Debug, Clone, clap::Args)]
pub struct Connection {
    /// Server address, e.g. `127.0.0.1:9700`.
    #[arg(long, global = true)]
    pub server: Option<String>,
    /// Harness home holding config.toml. Defaults to `~/.gongga`.
    #[arg(long, global = true)]
    pub home: Option<PathBuf>,
    /// This client's own directory: its events and its scrollback, never the
    /// server's. Defaults to `~/.gongga-client`.
    #[arg(long, global = true)]
    pub client_home: Option<PathBuf>,
    /// Connection key. Defaults to `server.key` in the harness home.
    #[arg(long, global = true)]
    pub key: Option<String>,
}

impl Connection {
    /// Where to dial and with which key, resolved once per process.
    pub fn endpoint(&self) -> anyhow::Result<Endpoint> {
        let addr = resolve_server(self)?;
        let key = resolve_key(self)
            .ok_or_else(|| anyhow!("no connection key: pass --key or set GONGGA_KEY"))?;
        Ok(Endpoint { addr, key })
    }
}

#[derive(Debug, Parser)]
#[command(name = "gongga-cli")]
pub struct Args {
    #[command(flatten)]
    pub conn: Connection,
    /// Never start a server for this client; the window waits instead.
    ///
    /// # Invariant
    ///
    /// The name SPEC gives it, `--client_only`, with the hyphenated spelling
    /// accepted as an alias: a flag the published spec spells one way and the
    /// binary another is a flag the reader cannot type.
    #[arg(long = "client_only", alias = "client-only", global = true)]
    pub client_only: bool,
    /// A script-driven window has no hands to dismiss the startup cover, and an invented keystroke is input nobody typed.
    /// # Invariant
    ///
    /// The cover only ever holds a frame: skipping it changes what is drawn, never
    /// what is read, so a harness that skips it is still the same window.
    #[arg(long = "no_cover", alias = "no-cover", global = true)]
    pub no_cover: bool,
    /// Accepted for older callers: this build never kills a process to stop it.
    ///
    /// # Invariant
    ///
    /// A stop is a protocol command; a refusal is reported, not overridden.
    #[arg(long, global = true)]
    pub force: bool,
    /// The UI's pid, passed by the UI when it starts this client as a child.
    ///
    /// # Invariant
    ///
    /// A server this client starts follows the UI, not the client: the window
    /// outliving a crashed client keeps its server. Hidden because only a UI
    /// writes it. See `docs/notes/client-pipe.md`.
    #[arg(long, hide = true, global = true)]
    pub parent: Option<u32>,
    /// The client process that spawned this successor during a client-only handoff.
    #[arg(long, hide = true, global = true)]
    pub evolve_from: Option<u32>,
    /// Local receipt file a handoff successor writes once ready.
    #[arg(long, hide = true, global = true)]
    pub evolve_receipt: Option<PathBuf>,
    /// Local phase baton a handoff successor advances.
    #[arg(long, hide = true, global = true)]
    pub evolve_phase: Option<PathBuf>,
    /// Skip this client's initial server stop/spawn: an `evolve swap` owns it.
    #[arg(long, hide = true, global = true)]
    pub evolve_wait_server: bool,
    /// Start the successor server of a UI handoff whose old server the window
    /// stopped.
    ///
    /// # Invariant
    ///
    /// A UI handoff of a window that owned its server stops that server before
    /// the successor window exists, so this client starts its replacement with
    /// the new TUI as `--parent`; the successor server settles the handoff
    /// (`docs/notes/client-ui-evolve.md`).
    #[arg(long, hide = true, global = true)]
    pub evolve_spawn_server: bool,
    #[command(subcommand)]
    pub command: Option<Sub>,
}

impl Args {
    /// Rejects a global flag written after the command name, where clap would
    /// hide it.
    ///
    /// # Invariant
    ///
    /// `serve --home` is the one exception: that command's subject *is* a home,
    /// so `gongga serve --home <dir>` reads as one sentence. Every other command
    /// takes the flag before its name, where clap can see it.
    pub fn check_flag_order(&self) -> anyhow::Result<()> {
        let Some(Sub::Cmd(command)) = &self.command else {
            return Ok(());
        };
        let serves = command.first().map(String::as_str) == Some("serve");
        // Every command flag takes one value, which may itself look like a flag:
        // walk pairs rather than match every token.
        let mut i = 1;
        while i < command.len() {
            let token = &command[i];
            let ordered = [
                "--server",
                "--home",
                "--client-home",
                "--key",
                "--no_cover",
                "--no-cover",
                "--client_only",
                "--client-only",
                "--parent",
                "--evolve-from",
                "--evolve-receipt",
                "--evolve-phase",
                "--evolve-wait-server",
                "--evolve-spawn-server",
                "--force",
            ];
            if let Some(flag) = ordered
                .iter()
                .find(|flag| token.as_str() == **flag || token.starts_with(&format!("{flag}=")))
                .filter(|flag| !(serves && **flag == "--home"))
            {
                anyhow::bail!(
                    "{flag} has to come before the command: `gongga {flag} <value> {} ...`",
                    command[0]
                );
            }
            i += if token.starts_with("--") && !token.contains('=') {
                2
            } else {
                1
            };
        }
        Ok(())
    }
}

#[derive(Debug, clap::Subcommand)]
pub enum Sub {
    /// The command itself, unknowable until the handshake; one per process.
    #[command(external_subcommand)]
    Cmd(Vec<String>),
}

/// Parses the command line, one way for both binaries, each naming itself.
pub fn parse_argv(name: &'static str, about: &'static str) -> Args {
    // `bin_name` is the word clap prints in `Usage:`; without it a bundle's help
    // answers as `gongga-cli.exe`.
    let matches = Args::command()
        .name(name)
        .bin_name(name)
        .about(about)
        .version(protocol::version_line())
        .get_matches();
    Args::from_arg_matches(&matches).expect("clap already rejected what it could not parse")
}

/// The subcommand a program that *carries* the command layer answers to for it.
///
/// See `docs/notes/tui-main.md`.
pub const CLI: &str = "cli";

/// The name a shell types, and the name this program answers to in a home's `bin`.
///
/// # Invariant
///
/// The crate's own name, not a short form: one name for the package, the program
/// and the link.
pub const COMMAND: &str = "gongga-cli";

/// The name this process was started as, which is what a reader can type back.
///
/// # Invariant
///
/// argv[0] rather than `COMMAND`, because the same code is also the `gongga` a
/// bundle carries (`bundle-main.md`): a message that tells someone to run
/// `gongga-cli` is wrong when the file on their disk is called `gongga`, and the
/// name is the only thing that knows which it is.
pub fn typed_name() -> String {
    // A bundle hands over to an extracted program, so argv[0] is that file; it
    // passes its own name in this variable.
    if let Some(named) = std::env::var("GONGGA_NAME")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
    {
        return named;
    }
    std::env::args_os()
        .next()
        .map(std::path::PathBuf::from)
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| COMMAND.to_string())
}

/// The name to answer `--help` with: what was typed, or this program's own.
///
/// # Invariant
///
/// `gongga-cli` is right when the file is called that, and wrong inside a bundle,
/// where the words typed were `gongga cli`. clap wants a `'static` str and this
/// runs once, so the leak is the whole of the cost.
pub fn spoken_name() -> &'static str {
    let name = std::env::var("GONGGA_NAME")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| COMMAND.to_string());
    Box::leak(name.into_boxed_str())
}

/// What this program says it is, wherever it is asked -- one layer, one sentence.
pub const ABOUT: &str = "Gongga harness commands: one command in, its events out";

/// The home this process works on: `--home`, then `GONGGA_HOME`, then `~/.gongga`.
pub fn home_of(args: &Args) -> std::path::PathBuf {
    home_dir(args.conn.home.as_deref())
}

/// Where this client keeps what it drew: `--client-home`, then the variable, then
/// `~/.gongga-client`.
///
/// # Invariant
///
/// Never the server's home and never derived from the greeting: a window's events
/// are this process's own record, so the place they live is this process's choice.
/// See `docs/notes/client-store.md`.
pub fn client_home_of(args: &Args) -> std::path::PathBuf {
    args.conn
        .client_home
        .clone()
        .or_else(|| std::env::var_os("GONGGA_CLIENT_HOME").map(std::path::PathBuf::from))
        .or_else(|| dirs::home_dir().map(|home| home.join(".gongga-client")))
        .unwrap_or_else(|| std::path::PathBuf::from(".gongga-client"))
}

/// The address this client would dial, as a name for the records about it.
///
/// # Invariant
///
/// From the client's own configuration, not from a greeting: two servers are two
/// records, and which one a window is talking to is known before it connects.
pub fn endpoint_name(conn: &Connection) -> String {
    match resolve_server(conn) {
        Ok(addr) => addr.to_string(),
        Err(_) => "unresolved".to_string(),
    }
}

// Where rendered output goes

/// A head's folded row: SPEC's `abstract`, with the space the mark leaves room for.
///
/// # Invariant
///
/// One place spells this, so the block a call opens with and the label its outcome
/// later replaces cannot differ by a space.
fn head_label(head: &protocol::Head) -> String {
    let text = head.summary();
    match text.is_empty() {
        true => String::new(),
        false => format!("{text} "),
    }
}

impl LineKind {
    /// The look of a server-named head kind.
    ///
    /// # Invariant
    ///
    /// The mapping is a style decision, so it lives here and not on the wire: the
    /// server says what a row is, and this crate decides how that reads.
    pub fn from_head(kind: protocol::HeadKind) -> Self {
        match kind {
            protocol::HeadKind::Call => LineKind::ToolCall,
            protocol::HeadKind::Ok => LineKind::ToolOutput,
            protocol::HeadKind::Failed => LineKind::ToolError,
            protocol::HeadKind::Reasoning => LineKind::Reasoning,
            protocol::HeadKind::Output => LineKind::Assistant,
            protocol::HeadKind::Cmd => LineKind::Command,
            protocol::HeadKind::Error => LineKind::Error,
        }
    }

    /// The one column an item of this kind is marked with.
    ///
    /// # Invariant
    ///
    /// SPEC gives `abstract`, `cmd` and `error` a coloured symbol and gives `output`
    /// none: a mark says "this is an item", so the one kind that is the answer
    /// itself carries no mark. Chosen here, never sent: the server says what a row
    /// *is*, and this crate says what that looks like.
    pub fn symbol(self) -> &'static str {
        match self {
            // SPEC names no item for these. An answer is prose; marking it would add a symbol SPEC does not name.
            LineKind::System | LineKind::Assistant => "",
            // SPEC: a user message carries a symbol too, and it is the pink.
            LineKind::User => "\u{276f}",
            LineKind::Inject => "\u{21b3}",
            LineKind::Command => "$",
            LineKind::Reasoning => "\u{25c7}",
            LineKind::ToolCall => "\u{25b8}",
            LineKind::ToolOutput => "\u{2713}",
            LineKind::ToolError => "\u{2715}",
            LineKind::Result => "\u{2192}",
            LineKind::Warning => "\u{26a0}",
            LineKind::Error => "!",
        }
    }

    /// The glyph and the space in front of the item's own words.
    ///
    /// # Invariant
    ///
    /// The one column SPEC colours: everything after it is the model's text, and the
    /// window draws that in its own ink rather than in this kind's.
    pub fn mark(self) -> String {
        match self.symbol() {
            "" => String::new(),
            symbol => format!("{symbol} "),
        }
    }

    /// Whether an item of this kind is SPEC's `abstraction`.
    /// reasoning behind it, or the harness speaking.
    pub fn folds(self) -> bool {
        matches!(
            self,
            LineKind::Reasoning
                | LineKind::ToolCall
                | LineKind::ToolOutput
                | LineKind::ToolError
                | LineKind::Inject
        )
    }
}

/// What a rendered line is; the front-end only colours it.
///
/// # Invariant
///
/// A closed set, so it may be written down: a window's own cache stores the kind a
/// block was drawn as, and a build that meets a kind it cannot name refuses the
/// record rather than guessing a colour. See `docs/notes/client-store.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// The harness talking about itself: connected, offline, a status word.
    System,
    /// The harness writing into the session: a start card, a notice, advice.
    ///
    /// # Invariant
    ///
    /// Its own kind, not `User`: the model reads the row as a user turn, and the
    /// reader has to see who wrote it. See `docs/notes/client-lib.md`.
    Inject,
    /// A command line, echoed: `/cmd` as typed, or `cmd --args` as it ran.
    ///
    /// # Invariant
    ///
    /// Its own kind, not `System`: the question and the model's thinking are two
    /// different things to read, and a colour that says "something happened" for
    /// both is a colour that says nothing.
    Command,
    User,
    Assistant,
    Reasoning,
    ToolCall,
    ToolOutput,
    ToolError,
    Result,
    /// A recoverable problem the harness reports without failing the turn.
    Warning,
    Error,
}

/// One session in the list the window draws on the left.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Listed {
    /// The server's own row id: the key its stored rows carry.
    ///
    /// # Invariant
    ///
    /// Travels with the name, because the copy files a transcript under this number
    /// and a name alone would file it under nothing. `0` is a row that does not state
    /// one.
    #[serde(default)]
    pub id: i64,
    pub name: String,
    /// The status word: `idle`, `running`, `wait`, `error`. A front-end without the
    /// protocol type can still draw it.
    pub status: String,
    /// SPEC's `full` pane title: the measurements, then what the session runs on.
    pub title: String,
    /// The session's directory in its own machine's spelling, when a server row holds one.
    #[serde(default)]
    pub cwd: String,
    /// The peer this session's shells run on; `None` is the server's machine.
    #[serde(default)]
    pub remote: Option<String>,
}

/// Everything the window needs to lay itself out, as SPEC's UI section has it.
///
/// # Invariant
///
/// One decision read two ways: SPEC's session list is every session's name, and
/// `shown` is the ones that also get a header and their events beside it. A name
/// appears in both, because the list is where a session is clicked -- it is not a
/// list of what is hidden.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Layout {
    /// Every session the server knows, in its order.
    pub listed: Vec<Listed>,
    /// Sessions drawn with a header and their events, in the split's own order.
    ///
    /// # Invariant
    ///
    /// The order the sessions were made in, not the list's: a pane is where the
    /// operator is reading, so a turn that ends elsewhere must not move it.
    pub shown: Vec<String>,
    /// The window `cmd` and `cmd_result` are drawn in.
    pub command: String,
    /// Every marked path, in name order.
    ///
    /// # Invariant
    ///
    /// The marks are server state and this is the whole set, so a front-end draws
    /// the list's bottom section from them: a session's pin is derived
    /// (`protocol::marked_by`) and never a field of its row.
    #[serde(default)]
    pub marks: Vec<String>,
    /// SPEC's `active_quota` rows: the providers asked most recently, the newest
    /// request first.
    pub quota: Vec<QuotaRow>,
}

/// SPEC's `active_quota` rows, spelled once for every front-end.
///
/// # Invariant
///
/// Only the numbers the provider reported appear, in SPEC's own units, and a row
/// with no figures says why: a balance nobody could read is not a zero balance.
/// See `docs/notes/client-lib.md`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuotaRow {
    /// The roster provider this row is about: a newer reading replaces this row and
    /// no other.
    pub provider: String,
    /// The ordinal of that provider's last request; higher is more recent.
    pub request: u64,
    pub text: String,
    /// Where the row is drawn: a fact, or the reason there is no fact.
    pub kind: LineKind,
}

/// How many of SPEC's `active_quota` rows are drawn.
///
/// # Invariant
///
/// The block's own number, never a budget on what the server keeps: a provider that
/// falls out is published again at its next step's end.
pub const QUOTA_PROVIDERS: usize = 3;

/// What the command line's window is called.
pub const COMMAND_WINDOW: &str = "cmd";

/// The key a call's own block is opened under, before its result exists.
///
/// # Invariant
///
/// The result's block is the same call id under [`RESULT_KEY`], so a front-end
/// pairs a call with its output by one rename and never keeps a second table.
/// Both spellings live here because the front-end is the one that pairs them.
pub const CALL_KEY: &str = "c:";

/// The key a call's output block is opened under: its result's.
pub const RESULT_KEY: &str = "t:";

/// The render-key namespace for one stored command row.
pub const COMMAND_ROW_PREFIX: &str = "cmd-row:";

/// One stored command row's render key, unique by transcript index.
///
/// # Invariant
///
/// One transcript index renders one object; command calls open no placeholder.
pub fn command_call_key(index: i64) -> String {
    format!("{CALL_KEY}{COMMAND_ROW_PREFIX}{index}")
}

/// One stored command result row's render key, unique by transcript index.
///
/// # Invariant
///
/// One transcript index renders one object; command calls open no placeholder.
pub fn command_result_key(index: i64) -> String {
    format!("{RESULT_KEY}{COMMAND_ROW_PREFIX}{index}")
}

/// The one command/result pair the non-session command area holds.
const NON_SESSION_CALL_ID: &str = "cmd:non-session";

/// Whether a result key is a command answer, not a tool result awaiting its verdict.
///
/// # Invariant
///
/// A sealed command answer is finished history; a tool result sealed without a
/// verdict is running state. The front-end's drop guard reads this one predicate,
/// so both spellings — the command area's own and a stored command row's — survive.
pub fn is_command_answer(key: &str) -> bool {
    key.strip_prefix(RESULT_KEY)
        .is_some_and(|row| row.starts_with(COMMAND_ROW_PREFIX) || row == NON_SESSION_CALL_ID)
}

/// Everything the client can ask a front-end to show; neither implementation
/// knows what produced the text.
pub trait Sink {
    /// A finished line, in the window `window` names.
    fn line(&mut self, window: &str, kind: LineKind, text: &str);
    /// A streamed block, in the window `window` names.
    fn stream(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
    );
    fn status(&mut self, text: &str);
    /// The harness's own news, never a command's line.
    fn note(&mut self, _kind: LineKind, _text: &str) {}
    /// How the window lays itself out. A front-end that ignores it shows one list.
    fn layout(&mut self, _layout: &Layout) {}
    /// Stamps the next live object in `window` with its transcript index.
    fn row(&mut self, _window: &str, _index: i64) {}
    /// One window's history outline: its nodes, this client's key marks merged.
    ///
    /// # Invariant
    ///
    /// The whole list, never a delta: a node is one turn, so the list is small and
    /// a change republishes it the way the roster does. A front-end that ignores
    /// it draws no outline.
    fn outline(&mut self, _window: &str, _nodes: &[protocol::OutlineNode]) {}
    /// Place the window's events at a transcript row the run now holds.
    ///
    /// # Invariant
    ///
    /// Sent only after the row joined the interval, so a front-end places a block
    /// it has; the scroll stays the operator's afterwards.
    fn jump(&mut self, _window: &str, _index: i64) {}
    /// Replaces the whole text of a block: a call's structure, once known.
    fn rewrite(&mut self, _window: &str, _key: &str, _text: &str) {}
    /// Replaces a streamed block with its whole final body and seals it.
    ///
    /// # Invariant
    ///
    /// The final body is a projection, not a delta: appending it would show both the
    /// streamed chunks and the agent's view. A sink that cannot rewrite uses the full
    /// body as one terminal stream instead.
    fn replace_stream(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
    ) {
        self.stream(window, key, kind, prefix, text, true);
    }

    /// [`Sink::stream`] with the paths this text draws; a markless site stays on it.
    fn stream_links(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
        links: &[protocol::PathMark],
    ) {
        let _ = links;
        self.stream(window, key, kind, prefix, text, done);
    }

    /// [`Sink::replace_stream`] for a body whose own text draws paths.
    fn replace_stream_links(
        &mut self,
        window: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        links: &[protocol::PathMark],
    ) {
        let _ = links;
        self.replace_stream(window, key, kind, prefix, text);
    }

    /// Describes a call with structured fields, and when it began:
    /// `started_at`, epoch ms, `0` when no row kept one.
    fn tool_call(
        &mut self,
        window: &str,
        key: &str,
        head: &protocol::Head,
        streamed: bool,
        started_at: i64,
    ) {
        let _ = started_at;
        if streamed {
            self.rewrite(window, key, &head.detail());
            self.relabel(
                window,
                key,
                &head_label(head),
                LineKind::from_head(head.kind),
            );
        } else {
            self.stream(
                window,
                key,
                LineKind::from_head(head.kind),
                &head_label(head),
                &head.detail(),
                true,
            );
        }
    }
    /// The label of a block that learned its outcome after opening, and that
    /// label's kind: SPEC's `tool_result{ok, time}`.
    ///
    /// # Invariant
    ///
    /// The text is the server's and the kind is the server's; the look of that
    /// kind is the front-end's, which is why the kind travels rather than a colour.
    fn relabel(&mut self, _window: &str, _key: &str, _tag: &str, _kind: LineKind) {}
    /// Empties the window `window` names: the session that wrote it is deleted.
    fn forget(&mut self, _window: &str) {}
    /// Drops a window's contents: SPEC's command area holds only the current pair.
    fn clear(&mut self, _window: &str) {}
    /// The session the sticky `session` names: what the keys scroll and what a
    /// click sets. See `docs/notes/client-lib.md`.
    fn sticky_session(&mut self, _name: Option<&str>) {}
    /// One quiet `read_path` chunk answer, or its failure.
    fn path_chunk(
        &mut self,
        _request: u64,
        _data: String,
        _offset: u64,
        _eof: bool,
        _error: Option<String>,
    ) {
    }

    /// A command's terminal outcome, by id.
    ///
    /// # Invariant
    ///
    /// Told for every answer, mine or not: a front-end that only watches its own
    /// still has to know which of its lines the server took. What it does with
    /// the news is its own -- SPEC's sticky follows an accepted `set_session`,
    /// and that entry is the front-end's to keep.
    fn settled(&mut self, _id: u64, _ok: bool) {}

    /// Finished rows inserted at the client's canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// The client has already ordered and deduplicated the page. `before` is the
    /// transcript index that must follow it. The default replays the rows for a
    /// front-end with no interval of its own; a stateful front-end overrides this
    /// with one insert. See `docs/notes/client-render-wire.md`.
    fn insert_page(&mut self, window: &str, rows: &[PastRow], _before: i64) {
        for row in rows {
            match row {
                PastRow::Call { key, head, .. } => {
                    self.stream(
                        window,
                        key,
                        LineKind::from_head(head.kind),
                        &head_label(head),
                        &head.detail(),
                        true,
                    );
                }
                PastRow::Line { kind, text, .. } => self.line(window, *kind, text),
                PastRow::Block {
                    key,
                    kind,
                    tag,
                    text,
                    ..
                } => self.stream(window, key, *kind, tag, text, true),
            }
        }
    }

    /// The window's run, replaced whole: the rows of one interval, oldest first.
    ///
    /// # Invariant
    ///
    /// Everything the window held goes, whatever it was. The run is the interval and
    /// nothing beside it, so a line the client drew itself is not kept across this.
    fn replace(&mut self, window: &str, rows: &[PastRow]) {
        self.clear(window);
        self.insert_page(window, rows, 1);
    }

    /// The run keeps only the closed transcript interval `[lo, hi]`.
    ///
    /// # Invariant
    ///
    /// Indexed objects outside the interval leave; index-zero live objects stay.
    /// The client owns the bound, so a front-end never counts objects from an end.
    fn trim(&mut self, _window: &str, _lo: i64, _hi: i64) {}

    /// A session stopped: its turn ended, and it waits for the operator.
    ///
    /// # Invariant
    ///
    /// Told once per turn that ended in this client's own session, never for a
    /// turn still running and never for one in a session another client owns.
    /// The notice itself is the client's own act at this same gate; this hook is
    /// the view's fact, so a front-end that ignores it changes no sound. See
    /// `docs/notes/client-lib.md` and `docs/notes/client-notice.md`.
    fn stopped(&mut self, _session: &str, _failed: bool) {}
}

/// One interval change, collected before it is drawn.
///
/// # Invariant
///
/// Its objects are finished when handed over: a call and its verdict are one
/// object, and a block is never left open. News that is not an object -- a note,
/// the layout, the sticky session -- is dropped. A tool's running result is live
/// state with no row, so an unfinished one is dropped too. See
/// `docs/notes/client-lib.md`.
#[derive(Default)]
pub(crate) struct Page {
    pub(crate) rows: Vec<PastRow>,
    /// Where the block under a key is, while the change is still being collected.
    at: HashMap<String, usize>,
    /// The transcript index currently being collected.
    index: i64,
}

impl Page {
    fn block(&mut self, key: &str) -> Option<&mut PastRow> {
        let at = self.at.get(key).copied()?;
        self.rows.get_mut(at)
    }
}

impl Sink for Page {
    fn line(&mut self, _window: &str, kind: LineKind, text: &str) {
        self.rows.push(PastRow::Line {
            index: self.index,
            kind,
            text: text.to_string(),
        });
    }

    fn stream(
        &mut self,
        _window: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        text: &str,
        done: bool,
    ) {
        // A running result has no row: a page holds finished objects only.
        if !done && key.starts_with(RESULT_KEY) {
            return;
        }
        // The newest object drawn into the block is where the block ends.
        let row_index = self.index;
        if let Some(PastRow::Block {
            index,
            kind: row_kind,
            tag: label,
            text: body,
            ..
        }) = self.block(key)
        {
            *index = row_index;
            // A verdict changes the placeholder's kind too, or a refill draws its raw body.
            *row_kind = kind;
            if !tag.is_empty() {
                label.clear();
                label.push_str(tag);
            }
            if done {
                body.clear();
            }
            body.push_str(text);
        } else {
            self.rows.push(PastRow::Block {
                index: self.index,
                key: key.to_string(),
                kind,
                tag: tag.to_string(),
                text: text.to_string(),
                rows: Vec::new(),
                code_blocks: Vec::new(),
            });
            if !done {
                self.at.insert(key.to_string(), self.rows.len() - 1);
            }
            return;
        }
        if done {
            self.at.remove(key);
        }
    }

    fn status(&mut self, _text: &str) {}

    /// A call is a row of the transcript, so a page of rows keeps it as one.
    ///
    /// # Invariant
    ///
    /// The default would flatten the call into the text it streams, and a window
    /// rebuilt from that page could no longer draw the call it is looking at --
    /// which is how a tool call was drawn once and then lost.
    fn tool_call(
        &mut self,
        _window: &str,
        key: &str,
        head: &protocol::Head,
        streamed: bool,
        _started_at: i64,
    ) {
        self.rows.push(PastRow::Call {
            index: self.index,
            key: key.to_string(),
            head: head.clone(),
            streamed,
        });
    }

    fn rewrite(&mut self, _window: &str, key: &str, text: &str) {
        if let Some(PastRow::Block { text: body, .. }) = self.block(key) {
            body.clear();
            body.push_str(text);
        }
    }

    fn relabel(&mut self, _window: &str, key: &str, tag: &str, kind: LineKind) {
        if let Some(PastRow::Block {
            tag: label,
            kind: row_kind,
            ..
        }) = self.block(key)
        {
            label.clear();
            label.push_str(tag);
            *row_kind = kind;
        }
    }
}

/// The one-shot mode's sink: it prints nothing, but it remembers what went
/// wrong.
#[derive(Default)]
struct NullSink {
    errors: Vec<String>,
}

impl NullSink {
    fn take_error(&mut self) -> Option<String> {
        self.errors.pop()
    }
}

impl Sink for NullSink {
    fn line(&mut self, _window: &str, kind: LineKind, text: &str) {
        if matches!(kind, LineKind::Error) {
            self.errors.push(text.to_string());
        }
    }
    /// The one-shot mode has no window: a note goes to stderr, so a pipe of JSON
    /// keeps carrying exactly the events.
    fn note(&mut self, kind: LineKind, text: &str) {
        eprintln!("{text}");
        if matches!(kind, LineKind::Error) {
            self.errors.push(text.to_string());
        }
    }
    fn stream(
        &mut self,
        _window: &str,
        _key: &str,
        _kind: LineKind,
        _prefix: &str,
        _text: &str,
        _done: bool,
    ) {
    }
    fn status(&mut self, _text: &str) {}
}

/// What an input line turned into.
pub enum Submission {
    /// Goes to the server.
    Send(ClientMessage),
    /// Handled locally: done, nothing to send.
    Local,
    /// Rejected, with the reason already reported through the sink.
    Rejected,
    /// Nothing was sent because there is no link; the line itself is valid.
    Offline,
}

// Client state

pub struct Client {
    catalog: Catalog,
    /// Where `skills/` is read. Nothing is written here: client state is the window's.
    home: PathBuf,
    /// Which sessions the front-end wants shown beside the list.
    ///
    /// # Invariant
    ///
    /// A view the front-end dictates: this layer keeps the names so the layout can
    /// answer with them, and never sets one itself. Client state is the window's.
    shown: Vec<String>,
    /// Which sessions belong to this client, so only their turn end is announced.
    ///
    /// # Invariant
    ///
    /// The window's answer, pushed on every sync: this layer never decides whose
    /// turn end is news. A session nobody marked is not in here, and its stop
    /// raises no notice. See `docs/notes/client-notice.md`.
    client_sessions: Vec<String>,
    /// Calls that streamed their arguments, by id: their structure fills that block.
    calls: HashSet<String>,
    /// Results that streamed output, by session and result key.
    ///
    /// # Invariant
    ///
    /// A terminal non-empty body for one of these replaces the streamed text: it is
    /// the stored provider projection, not another delta.
    streamed_results: HashSet<(String, String)>,
    /// Commands whose answers are still on their way.
    outstanding: HashSet<u64>,
    /// Sessions the form asked for, by command id, with the skills their first
    /// message states.
    ///
    /// # Invariant
    ///
    /// The context message is written only for a session this client just created:
    /// a refused `new_session` (a name already taken) must write into no session at
    /// all. See `docs/notes/client-lib.md`.
    new_sessions: HashMap<u64, (String, Vec<String>)>,
    /// Messages this client owes the server, built while applying an answer.
    ///
    /// # Invariant
    ///
    /// Sent by the runtime once the frame that queued them is applied, and dropped
    /// with the link: they are the client's own, never the operator's line, so a
    /// lost link gives none of them back as a draft.
    queued: Vec<ClientMessage>,
    /// The structured command currently shown in the non-session area.
    last_command: Option<protocol::Head>,
    /// Command lines sent and not answered yet, oldest first, by command id.
    ///
    /// # Invariant
    ///
    /// The words are the operator's until the server answers them: a line leaves
    /// this list on its `cmd_result`, and a link that ends first gives it back
    /// through `set_offline`. See `docs/notes/client-lib.md`.
    unconfirmed: Vec<(u64, String)>,
    sessions: Vec<SessionInfo>,
    /// Every marked path, in name order, as the server states it.
    ///
    /// # Invariant
    ///
    /// Server state, never a decision of this process: the greeting is the whole
    /// set and [`Event::MarkPath`] is one change. Every pin a row is drawn with is
    /// derived from it, so two windows cannot disagree about what is pinned.
    marks: BTreeSet<String>,
    /// The session list this client was handed before it ever dialled, from the
    /// window's own record of the last one it drew.
    ///
    /// # Invariant
    ///
    /// A prefix of nothing and no claim about a transcript: the rows carry no
    /// `created_at` and no `transcript`, so nothing here can be compared with a
    /// server -- they exist only so a window standing on no link has a list to
    /// draw. A greeting is the validation, so it clears them; a session the server
    /// drops afterwards is pruned rather than kept. See `docs/notes/tui-roster.md`.
    seeded: Vec<Listed>,
    model: String,
    next_id: u64,
    /// Commands the completion sent, by the remote each asked: a popup, not a line.
    quiet: HashMap<u64, String>,
    /// The same for a skill listing, keyed by the session that asked.
    quiet_skills: HashMap<u64, String>,
    /// Path-chunk reads in flight, by server command id: `(front-end request, asked offset)`.
    ///
    /// # Invariant
    ///
    /// One chunk is outstanding per front-end request, so draining this map on a
    /// lost link reports each failed fetch at most once.
    quiet_reads: HashMap<u64, (u64, u64)>,
    /// Outline reads in flight, by server command id: the session each asked for.
    quiet_outlines: HashMap<u64, String>,
    /// Whether a link is open right now; while false, all server knowledge is
    /// stale.
    connected: bool,
    /// Failed dials since the link went down, so silence is legible.
    attempts: u32,
    /// Set by `connect_server`; the front-end reads it and dials again.
    server_changed: bool,
    /// Set when the stream skipped events this client will never be handed.
    ///
    /// # Invariant
    ///
    /// The hole is the whole stream's, never one session's: a lost event may be a
    /// session's row or the name that says a session is gone, so nothing in this
    /// layer can work out what is missing. A greeting is the only whole picture, so
    /// the front-end reads this and dials again. See `docs/notes/client-lib.md`.
    holed: bool,
    /// The server said it is finishing a `cancel`. See `docs/notes/client-lib.md`.
    draining: bool,
    /// One validated-by-the-runtime evolution request from the server's event log.
    evolve: Option<crate::evolve::EvolveRequest>,
    /// Another home: part of the facts, which no note can wipe.
    home_note: Option<String>,
    /// SPEC's `active_quota` rows, newest request first, at most
    /// [`QUOTA_PROVIDERS`] of them.
    quota: Vec<QuotaRow>,
    /// The copy of the server's state, where its rows are written.
    store: Option<Store>,
    /// Replica rows queued for one commit at this runtime step's end. See `docs/notes/client-store.md`.
    pending_rows: Vec<PendingRow>,
    /// Where this client's own records are: the home it writes copies under, and the
    /// endpoint the copy it holds belongs to.
    ///
    /// # Invariant
    ///
    /// Kept beside the copy because clearing them needs both: a copy's path is this
    /// home, that endpoint, and the file's own name.
    state: Option<(PathBuf, String)>,
    /// Why the copies could not be cleared or opened: a status-line fact.
    copy_note: Option<String>,
    /// Per session: the interval its window's run holds, and what is on its way.
    /// See [`Window`].
    windows: HashMap<String, Window>,
    /// The position of the last event applied on this link: a jump is a hole.
    cursor: Option<u64>,
}

/// A closed interval of transcript rows, `[lo, hi]`.
///
/// # Invariant
///
/// Two numbers, with `lo == 0` empty, are the whole statement of what a run holds.
/// A row enters once, above, below or by replacement. Every index owns one render
/// object, in strictly increasing index order. See `docs/notes/client-lib.md`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Interval {
    lo: i64,
    hi: i64,
}

impl Interval {
    /// The interval `lo..=hi`, or the empty one when there is no such run of rows.
    fn span(lo: i64, hi: i64) -> Self {
        match lo >= 1 && hi >= lo {
            true => Self { lo, hi },
            false => Self::default(),
        }
    }

    fn is_empty(self) -> bool {
        self.lo == 0
    }

    fn contains(self, row: i64) -> bool {
        !self.is_empty() && self.lo <= row && row <= self.hi
    }

    fn contains_all(self, range: Interval) -> bool {
        !self.is_empty() && self.lo <= range.lo && range.hi <= self.hi
    }
}

/// Where the operator is looking, as the window last said.
///
/// # Invariant
///
/// The window's own geometry and not one row number: objects are counted from the
/// run's first, and the client names a row by adding the interval's first. `last`
/// may be the object still being written, which is the run's next row and not in the
/// interval yet. A window reports when this moves by a page or when `follows` turns,
/// never per frame. See `UiIntent::Viewport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    /// The object at the top of the window's viewport, counted from the run's first.
    first: usize,
    /// The object at the bottom of it.
    last: usize,
    /// The viewport ends at the newest object there is.
    follows: bool,
}

/// What one answer of `get_trajectory` already carries, and where it was read.
///
/// # Invariant
///
/// An answer is a snapshot taken at a stream position: an event published at or
/// before that position is inside it and is not news, whichever datagram arrives
/// first. It leaves when the stream has passed its position, every event from
/// before it having been read by then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    as_of: u64,
    rows: Interval,
}

/// What a request does to the interval when its answer lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FillKind {
    /// The run is the answer and nothing else.
    Replace,
    /// The answer goes above the interval, which then starts where the answer does.
    Above,
    /// The answer goes below the interval, which then ends where the answer does.
    Below,
}

/// Whether an event came from the live stream or a transcript page.
///
/// # Invariant
///
/// Only live calls enter `Window::running`; a page's verdict still closes one, but
/// its historical calls never become live state. See `docs/notes/client-lib.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EventSource {
    Live,
    Page,
}

/// A request in flight: what was asked for, and what the stream said meanwhile.
///
/// # Invariant
///
/// A row the stream publishes while the answer is on its way may be one the answer
/// carries, so row events wait in `buffered` and are judged once it lands: inside
/// the answer, or beyond it. An event that is no row is never held.
#[derive(Debug)]
struct Fill {
    /// The command's id, so its answer closes this fill.
    id: u64,
    kind: FillKind,
    /// The rows asked for, so the answer is read against exactly that.
    asked: Interval,
    /// The parts still being written, for an answer that reached the transcript's end.
    open: Vec<Event>,
    buffered: Vec<(u64, Event)>,
}

/// The structured head and server start time of a call whose result is still running.
#[derive(Debug, Clone)]
struct RunningCall {
    head: protocol::Head,
    started_at: i64,
}

/// One session's window: the interval its run holds, and what is on its way.
///
/// # Invariant
///
/// Runtime, never a row. A restart begins with every window empty; its first
/// viewport report asks for the tail. The server's own facts live in
/// `Client::sessions`, not here a second time. See `docs/notes/client-lib.md`.
#[derive(Debug, Default)]
struct Window {
    /// The rows the window's run holds: the client's single statement of them.
    held: Interval,
    /// The last viewport the window reported: the front-end's statement of the
    /// run it holds.
    ///
    /// # Invariant
    ///
    /// Ordinals are valid only for the ledger that reported them. `Replace`,
    /// `Insert`, and `Trim` clear this field; the front-end must report the new
    /// ledger before another interval update uses it. An empty run has no ordinal
    /// to report, so the first page is asked for without one: the pane's height
    /// is what sizes it.
    view: Option<View>,
    /// The request in flight, when one is. See [`Fill`].
    fill: Option<Fill>,
    /// The answers whose stream position the stream has not passed yet.
    snapshots: Vec<Snapshot>,
    /// Live rows the server published before it announced their number.
    ///
    /// # Invariant
    ///
    /// The operator's lines and a tool's verdict are published whole, followed by
    /// the transcript's new end. They wait here for that end, which gives the
    /// first of them its number; drawing them first would put an unnumbered
    /// object in the run and then draw the same row again from a refill.
    pending: Vec<(u64, Event)>,
    /// Numbered rows waiting above a held-interval gap, drawn in order when it closes.
    waiting_rows: BTreeMap<i64, (u64, Event)>,
    /// Calls the live stream opened and no final verdict has closed.
    ///
    /// # Invariant
    ///
    /// Running results have no transcript row, so a replacement page cannot carry
    /// them. The head and start time let the client rebuild both the result and its
    /// clock after replacing a window's history. See `docs/notes/client-lib.md`.
    running: BTreeMap<String, RunningCall>,
    /// The row still being written at the interval's end, when one is.
    ///
    /// # Invariant
    ///
    /// Only `held.hi + 1`. A row joins the interval when it is complete; until then
    /// it is the run's last object and not a row in it. No row below one still being
    /// written can exist, so nothing below is asked for while one is here.
    joining: Option<i64>,
    /// A written range below the transcript end that this run does not hold yet.
    ///
    /// # Invariant
    ///
    /// A head can be written after later rows already joined the run. The missing
    /// side is fetched as one page, including any gap, so `held` stays contiguous.
    owed: Option<Interval>,
    /// Rows an empty answer proved the transcript does not hold, at an edge the
    /// run would have to grow through.
    ///
    /// # Invariant
    ///
    /// An answer that joins nothing names the row the run's edge needed absent:
    /// an Above answer joins only at `held.lo - 1`, a Below one only at
    /// `held.hi + 1`. Asking again cannot make it appear; only a write of that row
    /// or a window starting over drops the mark, never a new end or a moved view.
    /// A refused range never holds another back: update asks the next side.
    absent: BTreeSet<i64>,
    /// Set when the server refused a range, so a window cannot spin.
    ///
    /// # Invariant
    ///
    /// Cleared by a greeting and nothing else: a refusal answers one range, not a moment.
    blocked: bool,
    /// The outline nodes the server stated for this session, in turn order.
    ///
    /// # Invariant
    ///
    /// Runtime like the interval: a greeting clears them and the shown set asks
    /// again, because the event log they are read from is the server's, not a
    /// table this copy keeps. Key marks are merged on the way out, never stored
    /// here: they are the client's own.
    outline: Vec<protocol::OutlineNode>,
    /// Whether this connection already asked for the outline.
    outline_fetched: bool,
    /// A transcript row a jump asked to place at the pane's top, not yet placed.
    ///
    /// # Invariant
    ///
    /// Consumed by the fill that brings the row into the interval: the placement
    /// is sent only once the run holds the row, and a greeting keeps the ask so
    /// the new stream fetches it again.
    jump: Option<i64>,
}

/// What the operator typed, for the purpose of echoing it back into the log.
#[derive(Clone, Copy)]
enum Echo<'a> {
    /// A `/command`, echoed as typed.
    Command,
    /// Prose, echoed as the command it expands to.
    Message(&'a str),
}

impl Client {
    /// Echoes what the operator typed on the command row, where its answer is read.
    ///
    /// # Invariant
    ///
    /// An answer without its question reads as a line of somebody else's transcript.
    /// The command row is the one place a line of the client's own is written: a
    /// session's window holds its transcript and nothing else. See
    /// `docs/notes/client-lib.md`.
    fn show(&mut self, sink: &mut dyn Sink, echo: &Echo<'_>, text: &str) {
        match echo {
            Echo::Command => {
                let head = self.command_head_from_text(text);
                self.show_head(sink, head);
            }
            Echo::Message(prose) => {
                let mut args = protocol::Args::new();
                args.insert("message".to_string(), prose.to_string());
                self.show_head(sink, protocol::Head::command("send_message", &args));
            }
        }
    }

    /// Parses the command spellings the front-end echoes into one summary head.
    fn command_head_from_text(&self, text: &str) -> protocol::Head {
        let text = text.strip_prefix('/').unwrap_or(text);
        if let Some(at) = text.find('{') {
            let name = text[..at].trim();
            if let Some(args) = serde_json::from_str::<serde_json::Value>(&text[at..])
                .ok()
                .and_then(|value| protocol::Args::from_json(value).ok())
            {
                return protocol::Head::command(name, &args);
            }
        }
        let mut words = text.splitn(2, char::is_whitespace);
        let name = words.next().unwrap_or_default();
        let rest = words.next().unwrap_or_default();
        let tokens = shell_words::split(rest).unwrap_or_default();
        let args = parse_args(&tokens, self.catalog.command(name).as_ref()).unwrap_or_default();
        protocol::Head::command(name, &args)
    }

    /// Shows one structured command and opens its running result row.
    ///
    /// # Invariant
    ///
    /// The command window is the client's own pair of rows (`last cmd` and its
    /// result), so it numbers them itself: the command is row 1, the result row 2.
    /// Every drawn object carries a row number; a block with no row is not a row.
    fn show_head(&mut self, sink: &mut dyn Sink, head: protocol::Head) {
        let window = self.command_window();
        sink.clear(&window);
        self.last_command = Some(head.clone());
        sink.row(&window, 1);
        sink.tool_call(
            &window,
            &format!("{CALL_KEY}{NON_SESSION_CALL_ID}"),
            &head,
            false,
            0,
        );
        sink.row(&window, 2);
        sink.stream(
            &window,
            &format!("{RESULT_KEY}{NON_SESSION_CALL_ID}"),
            LineKind::System,
            "⠋",
            "",
            false,
        );
        sink.row(&window, 0);
    }

    /// Shows a command whose structured arguments are already bound.
    fn show_command(&mut self, sink: &mut dyn Sink, name: &str, args: &protocol::Args) {
        self.show_head(sink, protocol::Head::command(name, args));
    }

    /// Writes the command row, replacing what it held.
    ///
    /// # Invariant
    ///
    /// SPEC's `last cmd | cmd_result` is a pair: a new command replaces the previous
    /// pair, while its own answer is appended by [`Client::answer`].
    fn row(&mut self, sink: &mut dyn Sink, kind: LineKind, text: &str) {
        if kind == LineKind::Command {
            let head = self.command_head_from_text(text);
            self.show_head(sink, head);
            return;
        }
        let window = self.command_window();
        self.last_command = None;
        sink.clear(&window);
        sink.row(&window, 1);
        sink.line(&window, kind, text);
        sink.row(&window, 0);
    }

    /// Writes the result below the command it answers.
    ///
    /// # Invariant
    ///
    /// The command and its result are two rows with their own marks. A read-only
    /// command lives only here and never becomes a session transcript row. See
    /// `docs/notes/client-lib.md`.
    pub fn answer(&mut self, kind: LineKind, text: &str, sink: &mut dyn Sink) {
        let window = self.command_window();
        if self.last_command.take().is_some() {
            let key = format!("{RESULT_KEY}{NON_SESSION_CALL_ID}");
            let label = format!("{text} ");
            sink.stream(&window, &key, kind, &label, "", true);
            sink.relabel(&window, &key, &label, kind);
            return;
        }
        sink.clear(&window);
        sink.row(&window, 1);
        sink.line(&window, kind, text);
        sink.row(&window, 0);
    }

    /// The command row, for a front-end that answered a line itself.
    ///
    /// # Invariant
    ///
    /// The window naming is this layer's, because only it knows which sessions
    /// exist: an answer goes where a command's answer goes, whatever ran it.
    pub fn say(&mut self, kind: LineKind, text: &str, sink: &mut dyn Sink) {
        self.row(sink, kind, text);
    }

    /// The echo of a command line, for a front-end that answered it itself.
    ///
    /// # Invariant
    ///
    /// The same window `run_client_command` would have used: the command row, where
    /// the answer to it is read.
    pub fn echo(&mut self, tokens: &[String], sink: &mut dyn Sink) {
        self.show(sink, &Echo::Command, &format!("/{}", tokens.join(" ")));
    }

    /// Echoes a command line already spelled out -- the JSON form -- as typed,
    /// where its answer is read.
    pub fn echo_command(&mut self, text: &str, sink: &mut dyn Sink) {
        self.show(sink, &Echo::Command, text);
    }

    /// Every session the server knows, in its order.
    pub fn sessions(&self) -> &[SessionInfo] {
        &self.sessions
    }

    /// The list the window draws: the server's rows, then the seeded ones.
    ///
    /// # Invariant
    ///
    /// One list, one order, for every reader -- the frame, the completion and the
    /// window names a command is echoed into -- so a seeded row and an announced
    /// one are not two sessions with one name. An announced name wins: the roster is
    /// what the window last knew, and the server is what is.
    /// See `docs/notes/tui-roster.md`.
    pub fn listed(&self) -> Vec<Listed> {
        let mut rows: Vec<Listed> = self
            .sessions
            .iter()
            .rev()
            .map(|s| Listed {
                id: s.id,
                name: s.name.clone(),
                status: match s.status {
                    SessionStatus::Idle => "idle",
                    SessionStatus::Running => "running",
                    SessionStatus::Wait => "wait",
                    SessionStatus::Error => "error",
                }
                .to_string(),
                title: title_note(s),
                cwd: s.cwd.clone(),
                remote: s.remote.clone(),
            })
            .collect();
        for row in &self.seeded {
            if !rows.iter().any(|held| held.name == row.name) {
                rows.push(row.clone());
            }
        }
        rows
    }

    /// Hands this client the list its window drew last, for a link that is not open
    /// yet.
    ///
    /// # Invariant
    ///
    /// Not a greeting: nothing here says how far any transcript reaches, so no
    /// session is declared drawn and nothing is fetched on its behalf. It buys a
    /// list to draw, and the first greeting takes it away again.
    pub fn seed_listed(&mut self, rows: Vec<Listed>) {
        self.seeded = rows;
    }

    /// The sessions a front-end wants drawn beside the list.
    ///
    /// # Invariant
    ///
    /// A view the front-end owns: this layer keeps the names so the layout can
    /// answer with them, and never decides one itself.
    ///
    /// # Invariant
    ///
    /// A window the front-end stops drawing is invalidated: its hidden events stay
    /// in the copy, so showing it again asks the server for the whole run. The entry
    /// stays, empty — interval, viewport and request — so nothing a new showing must
    /// not inherit survives and no report only a drawing makes is waited for.
    /// See docs/notes/client-lib.md.
    pub fn set_shown(&mut self, names: Vec<String>) {
        for name in &names {
            if !self.shown.contains(name)
                && let Some(window) = self.windows.get_mut(name)
            {
                *window = Window::default();
            }
        }
        self.shown = names;
    }

    /// The sessions the front-end is rendering: what the connection watches.
    pub fn shown(&self) -> &[String] {
        &self.shown
    }

    /// The sessions this client owns, as the window last said.
    ///
    /// # Invariant
    ///
    /// A view the front-end dictates, as [`Self::set_shown`] is: only these
    /// sessions' turn ends are announced, and the client raises the notice itself.
    /// See `docs/notes/client-notice.md`.
    pub fn set_client_sessions(&mut self, names: Vec<String>) {
        self.client_sessions = names;
    }

    /// What the front-end's own entries mean to a completion.
    ///
    /// # Invariant
    ///
    /// Three facts and no fourth: the sticky entries, the values used before them,
    /// and the session a bare message goes to. This layer stores neither; it answers
    /// from them.
    pub fn set_sticky_vocabulary(
        &self,
        entries: &sticky_value::Entries,
        used: Arc<Used>,
        message_session: Option<&str>,
    ) {
        self.catalog.set_sticky(entries, used);
        self.catalog.set_message_session(message_session);
    }

    /// The arguments of `line` whose value nothing in the catalog accepts.
    pub fn refused_values(&self, line: &str, args: &protocol::Args) -> Vec<(String, String)> {
        self.catalog.refused_values(line, args)
    }

    /// Whether a session goes by `name`: the server's word first, then the row this
    /// client was handed before it dialled.
    ///
    /// # Invariant
    ///
    /// The same names `listed` answers, and the reason it is a membership test rather
    /// than a scan of that list: the command window's name is decided by asking this
    /// in a loop, and a list built per question would be a vector per iteration.
    fn taken(&self, name: &str) -> bool {
        self.sessions.iter().any(|session| session.name == name)
            || self.seeded.iter().any(|row| row.name == name)
    }

    /// The window for a line that names no session, named so no session can take it.
    fn command_window(&self) -> String {
        let mut name = COMMAND_WINDOW.to_string();
        while self.taken(&name) {
            name.push(' ');
        }
        name
    }

    /// What a block opens with: the label says which part of the answer it is.
    ///
    /// # Invariant
    ///
    /// The session's name is never in the text: the window draws it, bracketed, in
    /// the list and in its own header. Two places saying it is how `[main] [main]
    /// ...` happened. See `docs/notes/client-lib.md`.
    fn tag(&self, _session: &str, label: &str) -> String {
        label.to_string()
    }

    /// How the window lays itself out: SPEC's UI section, as its lists.
    ///
    /// # Invariant
    ///
    /// Every session the server knows is listed whatever its window -- the list is
    /// where a session is clicked -- and `shown` is the ones drawn beside it. The
    /// two orders differ on purpose: the list by the turn that ended last, the
    /// split by when a session was made, so no pane moves under a reader.
    /// See `docs/notes/client-tree.md`.
    fn layout(&self) -> Layout {
        Layout {
            listed: self.listed(),
            shown: self.split(),
            command: self.command_window(),
            marks: self.marks.iter().cloned().collect(),
            quota: self.quota.clone(),
        }
    }

    /// The split's order: the sessions drawn beside the list, oldest first.
    ///
    /// # Invariant
    ///
    /// `created_at`, never the turn that ended: a frame the operator is reading
    /// must not be moved by a turn that finished somewhere else. A name the server
    /// no longer has is not drawn, and a name this client remembers while offline
    /// keeps the place it had, last. See `docs/notes/client-tree.md`.
    fn split(&self) -> Vec<String> {
        let mut held: Vec<&protocol::SessionInfo> = self
            .sessions
            .iter()
            .filter(|s| self.shown.contains(&s.name))
            .collect();
        held.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut names: Vec<String> = held.iter().map(|s| s.name.clone()).collect();
        for row in &self.seeded {
            if self.shown.contains(&row.name) && !names.contains(&row.name) {
                names.push(row.name.clone());
            }
        }
        names
    }

    fn new(catalog: Catalog, home: PathBuf) -> Self {
        // Where relative values are read until a session says: this process's,
        // which the greeting replaces with the server's.
        catalog.set_roots(&home, &std::env::current_dir().unwrap_or_default());
        Self {
            catalog,
            home,
            shown: Vec::new(),
            client_sessions: Vec::new(),
            outstanding: HashSet::new(),
            new_sessions: HashMap::new(),
            queued: Vec::new(),
            unconfirmed: Vec::new(),
            last_command: None,
            calls: HashSet::new(),
            streamed_results: HashSet::new(),
            sessions: Vec::new(),
            marks: BTreeSet::new(),
            seeded: Vec::new(),
            model: "-".to_string(),
            next_id: Self::seed_command_id(),
            quiet: HashMap::new(),
            quiet_skills: HashMap::new(),
            quiet_reads: HashMap::new(),
            quiet_outlines: HashMap::new(),
            connected: false,
            attempts: 0,
            draining: false,
            evolve: None,
            server_changed: false,
            home_note: None,
            quota: Vec::new(),
            store: None,
            pending_rows: Vec::new(),
            state: None,
            copy_note: None,
            windows: HashMap::new(),
            cursor: None,
            holed: false,
        }
    }

    /// Points at one endpoint's copy: the state this client reads and writes.
    ///
    /// # Invariant
    ///
    /// One endpoint is one state, so another address is another file and the link's
    /// own half goes with it. A copy this process cannot open leaves the client with
    /// none: nothing is guessed, and nothing is written anywhere else.
    pub fn repoint(&mut self, root: &Path, endpoint: &str) {
        self.flush_store_rows();
        self.state = Some((root.to_path_buf(), endpoint.to_string()));
        self.open_copy(root, endpoint);
        // Another endpoint is another server: no window of that one is a window of this.
        self.windows.clear();
        self.streamed_results.clear();
    }

    /// Opens the copy at `root`/`endpoint`, or says in the status line why not.
    ///
    /// # Invariant
    ///
    /// A copy this process cannot open leaves the client with none: nothing is
    /// guessed, and nothing is written anywhere else. The reason is a fact like
    /// another build's, so it sits beside those, and a copy that opens wipes it.
    fn open_copy(&mut self, root: &Path, endpoint: &str) {
        let path = crate::store::state_path(root, endpoint);
        match Store::open(&path) {
            Ok(store) => {
                self.store = Some(store);
                self.copy_note = None;
            }
            Err(error) => {
                self.store = None;
                self.copy_note = Some(format!("copy {}: {error}", path.display()));
            }
        }
    }

    /// Fits the copies under this client home to the shape a greeting states.
    ///
    /// # Invariant
    ///
    /// A copy of another shape is deleted and written again, never migrated: two
    /// shapes have no row in common, and a greeting republishes everything a copy
    /// holds. Only copies go -- `client.toml` and `roster/` are the window's own. A
    /// home that never stated a shape vouches for nothing, so its copies go too. See
    /// `docs/notes/client-store.md`.
    fn adopt_shape(&mut self, ship: u32) {
        let Some((root, endpoint)) = self.state.clone() else {
            return;
        };
        if crate::store::stamped(&root) == Some(ship) {
            return;
        }
        // The handle goes first: a copy still open cannot be removed on Windows.
        // Old-shape rows go with the files cleared here.
        self.pending_rows.clear();
        self.store = None;
        if let Err(error) =
            crate::store::clear(&root).and_then(|()| crate::store::stamp(&root, ship))
        {
            self.copy_note = Some(format!("copies {}: {error}", root.display()));
            return;
        }
        self.open_copy(&root, &endpoint);
    }

    /// The model the server reported, for a caller that only says what it reached.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Whether a `connect_server` moved this client, once per move.
    pub fn take_server_change(&mut self) -> bool {
        std::mem::take(&mut self.server_changed)
    }

    /// Whether the stream skipped events, once per hole.
    ///
    /// # Invariant
    ///
    /// The front-end's cue to dial again, because a greeting is the only thing that
    /// rebuilds a session list. Nothing here can repair itself: what was published
    /// in the hole was published once.
    pub fn take_hole(&mut self) -> bool {
        std::mem::take(&mut self.holed)
    }

    /// The first id this client will use.
    ///
    /// # Invariant
    ///
    /// Hard for separate processes to collide. Command results are connection-
    /// local, but distinct ids also keep logs and the rows they answer clear.
    fn seed_command_id() -> u64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        (nanos ^ ((std::process::id() as u64) << 32)) | 1
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Feeds one datagram from the link into the client, decoding it here.
    pub fn handle_bytes(&mut self, bytes: &[u8], sink: &mut dyn Sink) -> anyhow::Result<()> {
        let msg = decode_server(bytes)?;
        self.handle(msg, sink);
        Ok(())
    }

    /// The completion source for the input line, shared rather than copied.
    pub fn completer(&self) -> crate::SharedCompleter {
        Arc::new(self.catalog.clone())
    }

    /// The commands the server published, as published.
    pub fn commands(&self) -> Vec<protocol::CommandSpec> {
        self.catalog.commands()
    }

    /// One command's spec, without cloning the whole catalog for one lookup.
    pub(crate) fn command_spec(&self, name: &str) -> Option<protocol::CommandSpec> {
        self.catalog.command(name)
    }

    fn handle(&mut self, msg: ServerMessage, sink: &mut dyn Sink) {
        match msg {
            ServerMessage::Hello {
                ship,
                server,
                commands,
                sessions,
                marks,
                models,
                cursor,
                ..
            } => {
                self.model = server.model.clone();
                // Another shape goes before the list that fills it.
                self.adopt_shape(ship);
                // A redial is a resync, so a session deleted while this client was
                // away leaves the list here too.
                self.set_sessions(sessions, sink);
                // The marks are the whole set in a greeting, the way the list is.
                self.marks = marks.into_iter().collect();
                self.catalog.set_commands(commands);
                self.catalog.set_remotes(server.remotes.clone());
                self.catalog.set_models(models);
                self.catalog.set_default_model(&server.model);
                // Where a session with no directory of its own starts, and the
                // directory a relative value is read from until one says.
                self.catalog.set_roots(&self.home, Path::new(&server.cwd));
                // A greeting *is* the recovery: it carries the catalog and
                // sessions, so a redial comes up like a fresh client.
                self.connected = true;
                // A new stream invalidates requests, snapshot positions and refusals.
                for window in self.windows.values_mut() {
                    window.fill = None;
                    window.snapshots.clear();
                    window.blocked = false;
                    window.absent.clear();
                    // A new stream invalidates rows that were waiting above a gap.
                    window.waiting_rows.clear();
                    // The outline is the server's event log: ask again on this stream.
                    window.outline.clear();
                    window.outline_fetched = false;
                    // An unfinished row needs a fresh run and a fresh answer.
                    if window.joining.take().is_some() || !window.pending.is_empty() {
                        window.held = Interval::default();
                        window.pending.clear();
                    }
                }
                self.attempts = 0;
                self.draining = server.draining;
                // Where this link's stream starts.
                self.cursor = Some(cursor);
                // A greeting carries the whole list, so it answers a hole as well
                // as it opens a link.
                self.holed = false;
                // The announcement is the facts: the model and the session count.
                // A warning belongs beside them.
                let mine = self.home.clone();
                self.home_note = (!server.home.is_empty()
                    && !same_home(&server.home, mine.as_path()))
                .then(|| format!("home {}", server.home));
                self.refresh(sink);
            }
            ServerMessage::Denied { reason } => {
                sink.note(LineKind::Error, &format!("connection refused: {reason}"));
            }
            ServerMessage::Event { index, event } => self.handle_delta(index, event, sink),
        }
    }

    /// Records a `list_skills` answer, so the popup offers it on the next ask.
    fn fill_skills(&mut self, session: &str, data: &serde_json::Value) {
        let Some(rows) = data.get("skills").and_then(|v| v.as_array()) else {
            return;
        };
        let rows: Vec<(String, String)> = rows
            .iter()
            .filter_map(|row| {
                Some((
                    row.get("name")?.as_str()?.to_string(),
                    row.get("path")?.as_str()?.to_string(),
                ))
            })
            .collect();
        self.catalog.fill_skills(session, rows);
    }

    /// The outline reads this connection owes, and the nodes it already holds.
    ///
    /// # Invariant
    ///
    /// One quiet `ls_outline` per shown session that has not asked yet; the nodes
    /// already held are republished so a front-end showing a window again draws
    /// them without another round trip. A read's answer fills the outline and
    /// draws no command line. A server that publishes no `ls_outline` is asked
    /// nothing.
    pub fn outline_requests(&mut self, sink: &mut dyn Sink) -> Vec<ClientMessage> {
        let mut messages = Vec::new();
        if !self.connected || self.catalog.command("ls_outline").is_none() {
            return messages;
        }
        for name in self.shown.clone() {
            let (fetched, nodes) = {
                let window = self.windows.entry(name.clone()).or_default();
                (window.outline_fetched, window.outline.clone())
            };
            if !nodes.is_empty() {
                sink.outline(&name, &nodes);
            }
            if fetched || self.quiet_outlines.values().any(|asked| asked == &name) {
                continue;
            }
            let id = self.next_id();
            let mut args = protocol::Args::new();
            args.insert("session".to_string(), name.clone());
            self.quiet_outlines.insert(id, name.clone());
            if let Some(window) = self.windows.get_mut(&name) {
                window.outline_fetched = true;
            }
            messages.push(ClientMessage::Command {
                id,
                name: "ls_outline".to_string(),
                args,
                skill: None,
            });
        }
        messages
    }

    /// Publishes one window's outline as the server stated it, marks included.
    fn emit_outline(&self, session: &str, sink: &mut dyn Sink) {
        if let Some(window) = self.windows.get(session) {
            sink.outline(session, &window.outline);
        }
    }

    /// Records one `MarkPath` event: one path's mark changed on the server.
    ///
    /// # Invariant
    ///
    /// The set is the state and every pin is derived from it, so nothing else is
    /// touched here. A duplicate event changes nothing and asks for no repaint.
    fn apply_mark_path(&mut self, path: &str, marked: bool) -> bool {
        match marked {
            true => self.marks.insert(path.to_string()),
            false => self.marks.remove(path),
        }
    }

    /// Records one `OutlineMark` event: the mark changed on the server.
    ///
    /// # Invariant
    ///
    /// A node this window does not hold yet is left alone: the next `ls_outline`
    /// answer states the mark with the node. A duplicate event changes nothing.
    fn apply_outline_mark(&mut self, session: &str, index: i64, marked: bool, sink: &mut dyn Sink) {
        let Some(window) = self.windows.get_mut(session) else {
            return;
        };
        let Some(node) = window.outline.iter_mut().find(|node| node.index == index) else {
            return;
        };
        if node.marked == marked {
            return;
        }
        node.marked = marked;
        self.emit_outline(session, sink);
    }

    /// Records an `ls_outline` answer: the session's whole node list.
    fn fill_outline(&mut self, session: &str, data: &serde_json::Value, sink: &mut dyn Sink) {
        let Some(rows) = data.get("nodes").and_then(|v| v.as_array()) else {
            return;
        };
        let nodes: Vec<protocol::OutlineNode> = rows
            .iter()
            .filter_map(|row| {
                Some(protocol::OutlineNode {
                    turn: row.get("turn")?.as_i64()?,
                    index: row.get("index")?.as_i64()?,
                    label: row.get("label")?.as_str()?.to_string(),
                    marked: row.get("marked").and_then(|v| v.as_bool()).unwrap_or(false),
                })
            })
            .collect();
        if let Some(window) = self.windows.get_mut(session) {
            window.outline = nodes;
        }
        self.emit_outline(session, sink);
    }

    /// Appends the node one `turn_end` record states, once.
    ///
    /// # Invariant
    ///
    /// A record that states no answer row is no node, and a row already held is
    /// not added twice: a replay and the live stream may both carry the turn's end.
    fn append_outline_node(
        &mut self,
        session: &str,
        payload: &serde_json::Value,
        sink: &mut dyn Sink,
    ) {
        let (Some(turn), Some(index)) = (
            payload.get("turn").and_then(|v| v.as_i64()),
            payload.get("answer_index").and_then(|v| v.as_i64()),
        ) else {
            return;
        };
        let label = payload
            .get("answer")
            .and_then(|v| v.as_str())
            .and_then(|answer| answer.lines().map(str::trim).find(|line| !line.is_empty()))
            .unwrap_or_default()
            .to_string();
        let window = self.windows.entry(session.to_string()).or_default();
        if window.outline.iter().any(|node| node.index == index) {
            return;
        }
        window.outline.push(protocol::OutlineNode {
            turn,
            index,
            label,
            marked: false,
        });
        self.emit_outline(session, sink);
    }

    /// Asks that one transcript row be placed at the top of a session's pane.
    ///
    /// # Invariant
    ///
    /// The ask is kept until a fill brings the row into the interval: the client
    /// owns the interval, and the placement is sent only once the run holds the
    /// row. See [`Window::jump`].
    pub fn jump_to(&mut self, session: &str, index: i64) {
        if index < 1 {
            return;
        }
        self.windows.entry(session.to_string()).or_default().jump = Some(index);
    }

    /// Records a `list_paths` answer, so the popup offers it on the next ask.
    ///
    /// # Invariant
    ///
    /// The answer's `path` is the directory really read, and the question's is the key it
    /// is filed under: a question naming a machine and no directory is answered with that
    /// machine's own starting directory, which it alone can spell.
    fn fill_listing(&mut self, asked: &str, data: &serde_json::Value) {
        let field = |name: &str| data.get(name).and_then(|v| v.as_str()).unwrap_or_default();
        let Some(entries) = data.get("entries").and_then(|v| v.as_array()) else {
            return;
        };
        let rows: Vec<(String, bool)> = entries
            .iter()
            .filter_map(|entry| {
                Some((
                    entry.get("name")?.as_str()?.to_string(),
                    entry.get("dir")?.as_bool()?,
                ))
            })
            .collect();
        let read = field("path");
        self.catalog.fill_paths(asked, read, rows);
    }

    /// One event and its place in the stream.
    ///
    /// # Invariant
    ///
    /// A gap marks the whole stream holed: the missing event may be a session's
    /// deletion, not only a row. [`Client::take_hole`] tells the front-end to redial.
    /// A row is recorded, then judged against its window's interval by
    /// [`Client::show_row`]; anything else is drawn.
    fn handle_delta(&mut self, index: Option<u64>, mut event: Event, sink: &mut dyn Sink) {
        let Some(index) = index else {
            // A command answer is not the stream's copy of an unnumbered row.
            if !pending_row(&event) {
                self.handle_event(event, sink);
            }
            return;
        };
        if !self.advance_cursor(index) {
            return;
        }
        // Unrendered bodies are refused here too; rows with no session (evolve)
        // always pass, as they do on the server.
        if event.is_body()
            && !event
                .session()
                .is_none_or(|name| self.shown.iter().any(|shown| shown == name))
        {
            return;
        }
        let session = event.session().map(str::to_owned);
        let window = session.as_deref().and_then(|name| self.windows.get(name));
        // An answer carries what the stream had published at its position.
        if let Some(window) = window
            && window.snapshots.iter().any(|shot| index <= shot.as_of)
        {
            match &mut event {
                Event::Transcript { index, .. } => {
                    if window
                        .snapshots
                        .iter()
                        .any(|shot| shot.rows.contains(*index))
                    {
                        return;
                    }
                }
                Event::Session { session } => {
                    let known = self.transcript_of(&session.name).unwrap_or(0);
                    session.transcript = session.transcript.max(known);
                }
                _ => {}
            }
        }
        // A part with no row joins the row it will become; only a run reaching the transcript's end holds it.
        let at_end = session.as_deref().is_some_and(|name| self.at_end(name));
        match row_number(&event) {
            Some(row) => self.live_row(index, row, event, sink),
            None if pending_row(&event) => {
                if let Some(window) = self.windows.get_mut(session.as_deref().unwrap_or_default()) {
                    window.pending.push((index, event));
                }
            }
            None if row_of(&event) && !at_end => {}
            None => self.handle_event(event, sink),
        }
    }

    fn advance_cursor(&mut self, index: u64) -> bool {
        if self.cursor.is_some_and(|last| index <= last) {
            return false;
        }
        if self
            .cursor
            .is_some_and(|last| last.checked_add(1) != Some(index))
        {
            self.holed = true;
        }
        self.cursor = Some(index);
        !self.holed
    }

    /// One row the stream published, at stream position `pos`.
    ///
    /// # Invariant
    ///
    /// While a request is in flight its rows wait for the answer, which may carry
    /// them: the interval is judged once, against what the answer made it.
    fn live_row(&mut self, pos: u64, row: i64, event: Event, sink: &mut dyn Sink) {
        let name = event.session().map(str::to_owned).unwrap_or_default();
        let waiting = self
            .windows
            .get_mut(&name)
            .and_then(|window| window.fill.as_mut())
            .is_some();
        if !waiting {
            self.show_row_and_drain(pos, row, event, sink);
            return;
        }
        self.store_row(&name, row, &event);
        if let Some(fill) = self
            .windows
            .get_mut(&name)
            .and_then(|window| window.fill.as_mut())
        {
            fill.buffered.push((pos, event));
        }
    }

    /// Whether the window's run reaches the transcript's end: its next object is the
    /// transcript's next row.
    fn at_end(&self, name: &str) -> bool {
        let Some(window) = self.windows.get(name) else {
            return false;
        };
        !window.held.is_empty()
            && self
                .transcript_of(name)
                .is_some_and(|server| window.held.hi >= server)
    }

    /// The transcript's end, as the server last stated it for `name`.
    fn transcript_of(&self, name: &str) -> Option<i64> {
        self.sessions
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.transcript)
    }

    /// Records one row, and draws it where it keeps the window's run its interval.
    ///
    /// # Invariant
    ///
    /// Recorded always; drawn only as the interval's next row. A row already in
    /// the interval is a second copy. A row joins when complete, so nothing
    /// half-written is a row of the run. See `docs/notes/client-lib.md`.
    fn show_row(&mut self, pos: u64, row: i64, event: Event, sink: &mut dyn Sink) {
        let name = event.session().map(str::to_owned).unwrap_or_default();
        self.store_row(&name, row, &event);
        let Some(window) = self.windows.get_mut(&name) else {
            return;
        };
        if window
            .snapshots
            .iter()
            .any(|shot| pos <= shot.as_of && shot.rows.contains(row))
        {
            return;
        }
        let done = row_done(&event);
        // A chunk is the block being written, not a row: the interval gates complete rows.
        if !done {
            let next = row == window.held.hi + 1;
            sink.row(&name, row);
            self.handle_event(event, sink);
            sink.row(&name, 0);
            if next && let Some(window) = self.windows.get_mut(&name) {
                window.joining = Some(row);
            }
            return;
        }
        // Rows in the interval are whole. Later events are copies; an empty terminal closes without redrawing.
        if window.held.contains(row) {
            // A row already whole closes the write it named: left set, the mark
            // would hold every row below it back.
            if window.joining == Some(row) {
                window.joining = None;
            }
            if matches!(&event, Event::Response(e)
                if e.done && e.text.is_empty()
                    && !matches!(e.part, ResponsePart::Input | ResponsePart::Inject))
            {
                self.handle_event(event, sink);
            }
            return;
        }
        if row > window.held.hi + 1 {
            window.waiting_rows.insert(row, (pos, event));
            return;
        }
        let joining = row == window.held.hi + 1;
        if !joining {
            return;
        }
        sink.row(&name, row);
        self.handle_event(event, sink);
        sink.row(&name, 0);
        {
            let Some(window) = self.windows.get_mut(&name) else {
                return;
            };
            if joining {
                // The first row of all opens the interval as well as ending it.
                if window.held.is_empty() {
                    window.held.lo = row;
                }
                window.held.hi = row;
                window.joining = None;
            }
        }
    }

    /// Shows one row, then draws every complete row that its edge unblocked.
    ///
    /// # Invariant
    ///
    /// `drain_waiting_rows` calls `show_row` directly, so a long run never recurses.
    fn show_row_and_drain(&mut self, pos: u64, row: i64, event: Event, sink: &mut dyn Sink) {
        let name = event.session().map(str::to_owned).unwrap_or_default();
        self.show_row(pos, row, event, sink);
        self.drain_waiting_rows(&name, sink);
    }

    /// Draws numbered rows that were waiting above a gap, in transcript order.
    fn drain_waiting_rows(&mut self, name: &str, sink: &mut dyn Sink) {
        loop {
            let next = self
                .windows
                .get(name)
                .map_or(0, |window| window.held.hi + 1);
            let Some((pos, event)) = self
                .windows
                .get_mut(name)
                .and_then(|window| window.waiting_rows.remove(&next))
            else {
                break;
            };
            self.show_row(pos, next, event, sink);
        }
    }

    /// Queues one row of a transcript for the replica write at this step's end.
    ///
    /// # Invariant
    ///
    /// The row is serialized once here and committed in one transaction per runtime
    /// step by `flush_store_rows`, never with per-event autocommit on the receive path.
    fn store_row(&mut self, session: &str, index: i64, event: &Event) {
        if self.store.is_none() {
            return;
        }
        let Ok(display) = serde_json::to_string(event) else {
            return;
        };
        let (kind, call_id) = match event {
            Event::Response(e) => ("response", e.call_id.clone()),
            Event::ToolCall(e) => ("tool_call", Some(e.call_id.clone())),
            Event::ToolAnswer(e) => ("tool_answer", Some(e.call_id.clone())),
            Event::Log { .. } => ("log", None),
            _ => ("row", None),
        };
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        self.pending_rows.push(PendingRow {
            session: session.to_string(),
            index,
            kind: kind.to_string(),
            display,
            call_id,
            created_at,
        });
    }

    /// Commits queued replica rows to the open copy and reports a failure once.
    pub fn flush_store_rows(&mut self) {
        if self.pending_rows.is_empty() {
            return;
        }
        if let Some(store) = self.store.as_ref()
            && let Err(error) = store.upsert_rows(&self.pending_rows)
        {
            eprintln!(
                "client state copy write failed ({} rows): {error}",
                self.pending_rows.len()
            );
        }
        self.pending_rows.clear();
    }

    /// One event from the server, given to the front-end whatever window it names.
    ///
    /// # Invariant
    ///
    /// Every event is applied to the client's state copy, including a hidden
    /// session's rows. A front-end may decline to render a hidden window; showing
    /// it again refills that window from the copy. See `docs/notes/client-lib.md`.
    pub(crate) fn handle_event(&mut self, event: Event, sink: &mut dyn Sink) {
        self.handle_event_from(event, sink, EventSource::Live);
    }

    /// Applies one event, distinguishing live call state from a history page.
    fn handle_event_from(&mut self, event: Event, sink: &mut dyn Sink, source: EventSource) {
        match event {
            Event::Cmd { id, name, args, .. } => {
                // Neither the completion's questions nor a refill is the operator's
                // line: the window does not print what healed it.
                if self.quiet.contains_key(&id)
                    || self.quiet_reads.contains_key(&id)
                    || self.is_fill(id)
                {
                    return;
                }
                // Every command is the operator's line, answered on the row it was typed on. A session window holds only its transcript.
                self.outstanding.insert(id);
                self.show_command(sink, &name, &args);
            }
            Event::CmdResult { id, ok, result } => {
                self.unconfirmed.retain(|(other, _)| *other != id);
                // A request's answer says which rows it carries, nothing else.
                if self.settle_fill(id, ok, &result, sink) {
                    return;
                }
                if let Some((request, asked_offset)) = self.quiet_reads.remove(&id) {
                    let answer = if !ok {
                        (
                            String::new(),
                            asked_offset,
                            false,
                            Some(answer_text(&result)),
                        )
                    } else {
                        let base64 = result.get("data").and_then(|v| v.as_str());
                        let next = result
                            .get("offset")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(asked_offset);
                        let eof = result.get("eof").and_then(|v| v.as_bool());
                        match (base64, eof) {
                            (Some(chunk), Some(done)) => (chunk.to_string(), next, done, None),
                            _ => (
                                String::new(),
                                asked_offset,
                                false,
                                Some("read_path answer was not a chunk".to_string()),
                            ),
                        }
                    };
                    sink.path_chunk(request, answer.0, answer.1, answer.2, answer.3);
                    return;
                }
                if let Some(session) = self.quiet_outlines.remove(&id) {
                    if ok {
                        self.fill_outline(&session, &result, sink);
                    } else if let Some(window) = self.windows.get_mut(&session) {
                        // Asked again next time: a refusal is not an answer.
                        window.outline_fetched = false;
                    }
                    return;
                }
                // Before the row: an accepted command's news reaches the front-end.
                sink.settled(id, ok);
                if let Some(session) = self.quiet_skills.remove(&id) {
                    if ok {
                        self.fill_skills(&session, &result);
                    } else {
                        // Asked again next time: a refusal is not an answer.
                        self.catalog.fail_skills(&session);
                    }
                    return;
                }
                if let Some(remote) = self.quiet.remove(&id) {
                    if ok {
                        self.fill_listing(&remote, &result);
                    } else {
                        // Asked again next time: a refusal is not an answer.
                        self.catalog.fail_paths(&remote);
                    }
                    return;
                }
                if let Some((name, skills)) = self.new_sessions.remove(&id) {
                    // A form draws no command window: a refusal is the news it shows.
                    if ok {
                        self.queue_skills_context(&name, &skills);
                    } else {
                        let said = answer_text(&result);
                        if !said.is_empty() {
                            sink.note(LineKind::Error, &said);
                        }
                    }
                }
                self.outstanding.remove(&id);
                // The result answers the command row already drawn.
                let said = answer_text(&result);
                if !said.is_empty() {
                    let kind = if ok {
                        LineKind::Result
                    } else {
                        LineKind::Error
                    };
                    self.answer(kind, &said, sink);
                }
            }
            Event::Response(e) => self.handle_response(e, sink),
            Event::ToolCall(e) => self.handle_tool_call(e, sink, source),
            Event::ToolAnswer(e) => self.handle_tool_answer(e, sink, source),
            Event::Session { session } => {
                self.apply_session(session, sink);
                self.refresh(sink);
            }
            Event::SessionGone { name } => {
                self.drop_session(&name, sink);
                self.refresh(sink);
            }
            Event::OutlineMark {
                session,
                index,
                marked,
            } => {
                self.apply_outline_mark(&session, index, marked, sink);
            }
            Event::MarkPath { path, marked } => {
                if self.apply_mark_path(&path, marked) {
                    self.refresh(sink);
                }
            }
            // Where a session's transcript ends: a stamp, never a line of its own.
            Event::Transcript {
                session,
                index,
                first,
            } => {
                self.announce_transcript(&session, index, first, sink);
            }
            // An edited roster: silent, and the catalog follows it.
            Event::Models { models } => self.catalog.set_models(models),
            Event::Remotes { remotes } => self.catalog.set_remotes(remotes),
            Event::Commands { commands } => self.catalog.set_commands(commands),
            Event::Status {
                session,
                status,
                detail,
                outcome,
                continues,
            } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.name == session) {
                    s.status = status;
                }
                let label = match status {
                    SessionStatus::Idle => "idle",
                    SessionStatus::Running => "running",
                    SessionStatus::Wait => "wait",
                    SessionStatus::Error => "error",
                };
                // Why a session stopped is news. A cancel, another client, or a round the
                // server continues is not a stop.
                let failed = status == SessionStatus::Error;
                if let Some(detail) = detail {
                    let kind = match failed {
                        true => LineKind::Error,
                        false => LineKind::System,
                    };
                    sink.note(kind, &format!("{session}: {label} ({detail})"));
                }
                if matches!(status, SessionStatus::Idle | SessionStatus::Error)
                    && outcome != Some(TurnOutcome::Cancelled)
                    && self.client_sessions.contains(&session)
                    && !continues
                {
                    let body = if failed {
                        "the turn failed"
                    } else {
                        "the turn ended"
                    };
                    if let Err(e) = crate::notice::toast(&session, body) {
                        sink.note(
                            LineKind::Error,
                            &format!("the toast could not be shown: {e}"),
                        );
                    }
                    sink.stopped(&session, failed);
                }
                self.refresh(sink);
            }
            // SPEC's three numbers for a full pane's title: a delta, so a view
            // that is scrolled up stays put as they change.
            Event::Usage(e) => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.name == e.session) {
                    s.usage = e.usage;
                }
                self.refresh(sink);
            }
            // SPEC's `active_quota` rows: a reading replaces its own provider's
            // row, and the oldest request leaves.
            Event::Quota(quota) => {
                let row = quota_row(&quota);
                let mut rows = std::mem::take(&mut self.quota);
                match rows.iter_mut().find(|held| held.provider == row.provider) {
                    Some(held) => *held = row,
                    None => rows.push(row),
                }
                rows.sort_by(|a, b| {
                    b.request
                        .cmp(&a.request)
                        .then_with(|| a.provider.cmp(&b.provider))
                });
                rows.truncate(QUOTA_PROVIDERS);
                let replaced = std::mem::replace(&mut self.quota, rows);
                if replaced != self.quota {
                    self.refresh(sink);
                }
            }
            Event::Record { kind, payload, .. } if kind == "evolve" => {
                if let Ok(request) = serde_json::from_value(payload) {
                    self.evolve = Some(request);
                }
            }
            // The row `cancel` writes first: the notice, and who asked.
            Event::Record { kind, .. } if kind == SERVER_STOP => {
                if !self.draining {
                    self.draining = true;
                    self.refresh(sink);
                }
            }
            // A log row is data. The window is told what was said and names the session; `events` asks for the rest.
            Event::Record {
                kind,
                session: Some(session),
                payload,
                ..
            } if kind == "turn_end" => {
                self.append_outline_node(&session, &payload, sink);
            }
            Event::Record { .. } => {}
            Event::Log {
                level,
                message,
                session,
                index,
            } => {
                let kind = match level {
                    LogLevel::Debug | LogLevel::Info => LineKind::System,
                    LogLevel::Warn => LineKind::Warning,
                    LogLevel::Error => LineKind::Error,
                };
                match (session, index) {
                    // An indexed session log is the stored row, not a status note.
                    // Its text already names the session.
                    (Some(session), Some(_)) => sink.line(&session, kind, &message),
                    (Some(session), None) => sink.note(kind, &format!("{session}: {message}")),
                    (None, _) => sink.note(kind, &message),
                }
            }
        }
    }

    /// Takes the evolution request the server published, if one arrived.
    pub(crate) fn take_evolve(&mut self) -> Option<crate::evolve::EvolveRequest> {
        self.evolve.take()
    }

    fn handle_response(&mut self, e: ResponseEvent, sink: &mut dyn Sink) {
        // The operator's own words, replayed: a line, exactly as the echo that
        // wrote them live put it there.
        if matches!(e.part, ResponsePart::Input | ResponsePart::Inject) {
            let kind = match e.part {
                ResponsePart::Inject => LineKind::Inject,
                _ => LineKind::User,
            };
            let window = e.session.clone();
            sink.line(&window, kind, &e.text);
            return;
        }
        let key = part_key(&e);
        let (kind, label) = part_style(e.part);
        // The tag says which part of the answer this is; the window says who speaks.
        let prefix = self.tag(&e.session, label);
        let window = e.session.clone();
        let done = e.done && e.part != ResponsePart::ToolCall;
        sink.stream(&window, &key, kind, &prefix, &e.text, done);
    }

    /// One unfinished part a refill answer carried: the block set to the text it
    /// states.
    ///
    /// # Invariant
    ///
    /// The text is the whole body as of the answer's stream position, never a delta:
    /// the block is set to it rather than grown by it, and the stream's own events up
    /// to that position are not news. A block the window holds is cleared by an empty
    /// rewrite and then takes the text; one it lacks is opened by it. See
    /// `docs/notes/client-lib.md`.
    fn open_part(&mut self, event: Event, as_of: u64, sink: &mut dyn Sink) {
        let e = match event {
            Event::Response(e) => e,
            other => {
                self.handle_event(other, sink);
                return;
            }
        };
        let (kind, label) = part_style(e.part);
        let key = part_key(&e);
        let prefix = self.tag(&e.session, label);
        sink.rewrite(&e.session, &key, "");
        sink.stream(&e.session, &key, kind, &prefix, &e.text, false);
        if e.index > 0
            && let Some(window) = self.windows.get_mut(&e.session)
        {
            window.snapshots.push(Snapshot {
                as_of,
                rows: Interval::span(e.index, e.index),
            });
        }
    }

    /// A tool the model asked for: one block per call, so two calls in one turn
    /// stay two items.
    ///
    /// # Invariant
    ///
    /// The call id pairs this block with its result; their bodies stay separate.
    fn handle_tool_call(
        &mut self,
        e: protocol::ToolCallEvent,
        sink: &mut dyn Sink,
        source: EventSource,
    ) {
        let command = e.call_id.starts_with(protocol::COMMAND_CALL_PREFIX);
        let key = if command {
            command_call_key(e.index)
        } else {
            format!("{CALL_KEY}{}", e.call_id)
        };
        if command {
            // Invariant: one transcript index renders one object; no result placeholder.
            sink.tool_call(&e.session, &key, &e.head, false, e.started_at);
            return;
        }
        let first = self.calls.insert(e.call_id.clone());
        let streamed = !first;
        if source == EventSource::Live
            && let Some(window) = self.windows.get_mut(&e.session)
        {
            window.running.insert(
                e.call_id.clone(),
                RunningCall {
                    head: e.head.clone(),
                    started_at: e.started_at,
                },
            );
        }
        sink.tool_call(&e.session, &key, &e.head, streamed, e.started_at);
        if first || source == EventSource::Live {
            // Argument streaming is over; open the running result now.
            let result = format!("{RESULT_KEY}{}", e.call_id);
            sink.row(&e.session, 0);
            sink.stream(&e.session, &result, LineKind::System, "⠋", "", false);
        }
    }

    /// A call's output, as one item: SPEC's `tool_result{ok, time (spent)}`.
    ///
    /// # Invariant
    ///
    /// Call and result are separate blocks, paired by call id. The structured call
    /// opens a running result; only the final verdict supplies ✓/✕. An stderr chunk
    /// is output, not a failed call. The label is the verdict alone, because the
    /// call's summary is the row above and a result that repeated it would say the
    /// same tool twice.
    fn handle_tool_answer(
        &mut self,
        e: ToolAnswerEvent,
        sink: &mut dyn Sink,
        _source: EventSource,
    ) {
        // A result is its own transcript object: stamp it before streaming so it joins the indexed prefix in order.
        sink.row(&e.session, e.index);
        let command = e.call_id.starts_with(protocol::COMMAND_CALL_PREFIX);
        let key = if command {
            command_result_key(e.index)
        } else {
            format!("{RESULT_KEY}{}", e.call_id)
        };
        let (kind, done) = match &e.head {
            Some(head) if command => {
                let kind = match head.kind {
                    protocol::HeadKind::Ok => LineKind::Result,
                    protocol::HeadKind::Failed => LineKind::Error,
                    _ => LineKind::from_head(head.kind),
                };
                (kind, true)
            }
            Some(head) => (LineKind::from_head(head.kind), true),
            // A non-command output chunk is tool output even before its verdict arrives.
            None if command => (LineKind::System, false),
            None => (LineKind::ToolOutput, false),
        };
        let stream_key = (e.session.clone(), key.clone());
        if !command && !done {
            self.streamed_results.insert(stream_key.clone());
        }
        let replace =
            done && !command && !e.text.is_empty() && self.streamed_results.remove(&stream_key);
        if done {
            self.streamed_results.remove(&stream_key);
        }
        if done
            && !command
            && let Some(window) = self.windows.get_mut(&e.session)
        {
            window.running.remove(&e.call_id);
        }
        let outcome = match &e.head {
            Some(head) => head_label(head),
            // Keep the placeholder's label while output arrives.
            None if !command && self.calls.contains(&e.call_id) => String::new(),
            None => "⠋".to_string(),
        };
        // A verdict changes the existing result's label, never its identity.
        if replace {
            sink.replace_stream_links(&e.session, &key, kind, &outcome, &e.text, &e.links);
        } else {
            sink.stream_links(&e.session, &key, kind, &outcome, &e.text, done, &e.links);
        }
        if done {
            sink.relabel(&e.session, &key, &outcome, kind);
        }
    }

    /// Replaces the session list, telling the front-end what left it.
    ///
    /// # Invariant
    ///
    /// A name leaving the list is a deletion: both announcements carry every
    /// session, and nothing else takes one out. Its window is emptied here,
    /// because the server hands the name out again -- a new session must not open
    /// on the deleted one's lines. See `docs/notes/client-lib.md`.
    fn set_sessions(&mut self, sessions: Vec<SessionInfo>, sink: &mut dyn Sink) {
        let current: HashMap<_, _> = sessions
            .iter()
            .map(|row| (row.name.as_str(), row))
            .collect();
        let gone: Vec<String> = self
            .sessions
            .iter()
            .filter(|old| {
                !current.get(old.name.as_str()).is_some_and(|row| {
                    row.created_at == old.created_at && row.transcript >= old.transcript
                })
            })
            .map(|old| old.name.clone())
            .collect();
        for name in gone {
            sink.forget(&name);
            self.forget_session(&name);
        }
        let stale_seeded: Vec<String> = self
            .seeded
            .iter()
            .filter(|old| !current.contains_key(old.name.as_str()))
            .map(|old| old.name.clone())
            .collect();
        for name in stale_seeded {
            self.forget_copy(&name);
            sink.forget(&name);
        }
        self.catalog.set_sessions(sessions.clone());
        let names: std::collections::HashSet<String> =
            current.keys().map(|name| (*name).to_string()).collect();
        drop(current);
        if let Some(store) = self.store.as_ref()
            && let Err(error) = store.upsert_sessions(&sessions)
        {
            eprintln!("client state copy sessions write failed: {error}");
        }
        for row in &sessions {
            self.windows.entry(row.name.clone()).or_default();
        }
        self.sessions = sessions;
        self.seeded.clear();
        self.windows.retain(|name, _| names.contains(name));
    }

    /// Records what the server says about one session.
    ///
    /// # Invariant
    ///
    /// The session row is the copy's, and a window exists for every session the
    /// server has: one with nothing in it asks for nothing.
    fn stamp_server(&mut self, row: &SessionInfo) {
        if let Some(store) = self.store.as_ref()
            && let Err(error) = store.upsert_session(row)
        {
            eprintln!("client state copy session write failed: {error}");
        }
        self.windows.entry(row.name.clone()).or_default();
    }

    /// Forgets a session's window and its rows in the copy.
    ///
    /// # Invariant
    ///
    /// A name leaving the server is a deletion, and a name handed out again is a
    /// different transcript: the window goes rather than being stood on.
    fn forget_session(&mut self, name: &str) {
        self.windows.remove(name);
        self.streamed_results.retain(|(session, _)| session != name);
        self.forget_copy(name);
    }

    /// One session row arrived: created, or changed.
    fn apply_session(&mut self, row: SessionInfo, sink: &mut dyn Sink) {
        let previous = self.sessions.iter().find(|s| s.name == row.name).cloned();
        let replaced = previous
            .as_ref()
            .is_some_and(|old| old.created_at != row.created_at);
        self.seeded.retain(|held| held.name != row.name);
        if replaced {
            sink.forget(&row.name);
            self.forget_session(&row.name);
        }
        self.stamp_server(&row);
        match self.sessions.iter_mut().find(|s| s.name == row.name) {
            Some(held) => *held = row,
            None => self.sessions.push(row),
        }
        self.sessions.sort_by(newest_turn_first);
        self.catalog.set_sessions(self.sessions.clone());
        self.refresh(sink);
    }

    /// One session left: its window is emptied.
    fn drop_session(&mut self, name: &str, sink: &mut dyn Sink) {
        self.sessions.retain(|s| s.name != name);
        self.seeded.retain(|held| held.name != name);
        self.forget_session(name);
        self.catalog.set_sessions(self.sessions.clone());
        sink.forget(name);
        self.refresh(sink);
    }

    /// Where a session's transcript ends, as the server last wrote it.
    ///
    /// # Invariant
    ///
    /// A whole-write watermark can move backwards when a failed step or a checkpoint
    /// cuts rows. The window goes with it, and its next viewport report asks for what
    /// there is now. A range write below the end only re-stamps that range and leaves
    /// the end where it was.
    fn announce_transcript(
        &mut self,
        session: &str,
        index: i64,
        first: Option<i64>,
        sink: &mut dyn Sink,
    ) {
        if let Some(from) = first
            && let Some(window) = self.windows.get_mut(session)
            && let range = Interval::span(from, index)
            && !range.is_empty()
        {
            window.owed = Some(match window.owed {
                Some(owed) => Interval::span(owed.lo.min(range.lo), owed.hi.max(range.hi)),
                None => range,
            });
            // The server says these rows were written; an earlier empty answer did
            // not prove they would stay absent.
            let written: Vec<i64> = window.absent.range(range.lo..=range.hi).copied().collect();
            for row in written {
                window.absent.remove(&row);
            }
        }
        // The row this announcement names exists now, whatever an older answer said.
        if let Some(window) = self.windows.get_mut(session) {
            window.absent.remove(&index);
        }
        let known = self.transcript_of(session).unwrap_or(0);
        let cut = first.is_none() && index < known;
        let pending = if first.is_none() && !cut {
            self.windows
                .get_mut(session)
                .map(|window| std::mem::take(&mut window.pending))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !pending.is_empty() {
            let first_row = index - pending.len() as i64 + 1;
            for (offset, (pos, mut event)) in pending.into_iter().enumerate() {
                set_row(&mut event, first_row + offset as i64);
                self.show_row(pos, first_row + offset as i64, event, sink);
            }
        }
        // Only an announcement naming the streamed row itself closes it.
        if let Some(window) = self.windows.get_mut(session)
            && let Some(open) = window.joining.filter(|open| *open == index)
        {
            if window.held.is_empty() {
                window.held.lo = open;
            }
            // The open row is the run's next one; rows already above it are never cut back out.
            window.held.hi = window.held.hi.max(open);
            window.joining = None;
        }
        // Every held.hi advance drains rows parked above the gap it closed.
        self.drain_waiting_rows(session, sink);
        if cut {
            sink.forget(session);
            self.forget_session(session);
            self.windows.entry(session.to_string()).or_default();
        }
        if let Some(row) = self.sessions.iter_mut().find(|s| s.name == session) {
            row.transcript = match first {
                None => index,
                Some(_) => row.transcript.max(index),
            };
        }
    }

    /// Whether `id` is a request this layer asked for and is still waiting on.
    ///
    /// # Invariant
    ///
    /// A request's answer has already left its window when its rows replay, so
    /// the history it restates is drawn: only a question still in flight is the one
    /// the window must not print as the operator's line.
    fn is_fill(&self, id: u64) -> bool {
        self.windows
            .values()
            .any(|window| window.fill.as_ref().is_some_and(|fill| fill.id == id))
    }

    /// The answer sends the run's new rows to the window. The interval carries that decision onward; interim rows are judged.
    /// # Invariant
    ///
    /// The answer joins only the rows adjacent to the interval, so a row enters
    /// once. Events published at or before its position are already inside it. A
    /// refusal asks nothing more until a greeting. See `docs/notes/client-lib.md`.
    fn settle_fill(
        &mut self,
        id: u64,
        ok: bool,
        result: &serde_json::Value,
        sink: &mut dyn Sink,
    ) -> bool {
        let Some(name) = self
            .windows
            .iter()
            .find(|(_, window)| window.fill.as_ref().is_some_and(|fill| fill.id == id))
            .map(|(name, _)| name.clone())
        else {
            return false;
        };
        let Some(fill) = self
            .windows
            .get_mut(&name)
            .and_then(|window| window.fill.take())
        else {
            return true;
        };
        self.outstanding.remove(&id);
        let Some(rows) = rows_of(result).filter(|_| ok) else {
            if let Some(window) = self.windows.get_mut(&name) {
                window.blocked = true;
            }
            sink.note(
                LineKind::Error,
                &format!(
                    "{name}: its transcript could not be read: {}",
                    answer_text(result)
                ),
            );
            self.judge(fill.buffered, sink);
            return true;
        };
        let Fill {
            kind,
            asked,
            open,
            buffered,
            ..
        } = fill;
        let last = self
            .sessions
            .iter()
            .find(|s| s.name == name)
            .map_or(0, |row| row.transcript);
        let through = asked.hi.min(last);
        let as_of = self.cursor.unwrap_or(0);
        let mut answer: std::collections::BTreeMap<u64, Event> = std::collections::BTreeMap::new();
        let mut open = open;
        for (index, event) in rows {
            match index {
                Some(index) => {
                    answer.insert(index, event);
                }
                None => open.push(event),
            }
        }
        let held = self
            .windows
            .get(&name)
            .map_or(Interval::default(), |window| window.held);
        let take = match kind {
            FillKind::Replace => asked,
            FillKind::Above => Interval::span(asked.lo, held.lo - 1),
            FillKind::Below => Interval::span(held.hi + 1, asked.hi),
        };
        let mut returned = Vec::new();
        let mut returned_ranges: Vec<Interval> = Vec::new();
        for (index, event) in answer {
            let row = index as i64;
            if !take.contains(row) {
                continue;
            }
            self.store_row(&name, row, &event);
            match returned_ranges.last_mut() {
                Some(last) if row == last.hi + 1 => last.hi = row,
                _ => returned_ranges.push(Interval::span(row, row)),
            }
            returned.push((row, event));
        }
        let returned = joinable_rows(returned, kind, held);
        let joined = match (returned.first(), returned.last()) {
            (Some((first, _)), Some((last, _))) => Interval::span(*first, *last),
            _ => Interval::default(),
        };
        let mut page = Page::default();
        let mut unanswered = BTreeMap::new();
        for (row, event) in returned {
            page.index = row;
            match &event {
                Event::ToolCall(e) => {
                    unanswered.insert(
                        e.call_id.clone(),
                        RunningCall {
                            head: e.head.clone(),
                            started_at: e.started_at,
                        },
                    );
                }
                Event::ToolAnswer(e) if e.head.is_some() => {
                    unanswered.remove(&e.call_id);
                }
                _ => {}
            }
            self.handle_event_from(event, &mut page, EventSource::Page);
        }
        let whole = through == last;
        let active = whole
            && self.sessions.iter().any(|row| {
                row.name == name
                    && matches!(row.status, SessionStatus::Wait | SessionStatus::Running)
            });
        let mut restore = self
            .windows
            .get(&name)
            .map(|window| window.running.clone())
            .unwrap_or_default();
        if active {
            restore.extend(unanswered);
        }
        {
            let Some(window) = self.windows.get_mut(&name) else {
                return true;
            };
            match kind {
                FillKind::Replace => {
                    sink.replace(&name, &page.rows);
                    window.held = joined;
                    window.joining = None;
                    window.view = None;
                    // A jump this fill satisfied places its row; one it did not is
                    // spent, so an absent row cannot ask forever.
                    if let Some(jump) = window.jump.take()
                        && window.held.contains(jump)
                    {
                        sink.jump(&name, jump);
                    }
                    // Running results have no row in the page. Reopen each call
                    // with its server start time, then its result placeholder.
                    for (call_id, call) in &restore {
                        let call_key = format!("{CALL_KEY}{call_id}");
                        sink.tool_call(&name, &call_key, &call.head, true, call.started_at);
                        let result = format!("{RESULT_KEY}{call_id}");
                        sink.stream(&name, &result, LineKind::System, "⠋", "", false);
                    }
                }
                FillKind::Above => {
                    if !joined.is_empty() {
                        sink.insert_page(&name, &page.rows, held.lo);
                        window.held.lo = joined.lo;
                        window.view = None;
                    }
                }
                FillKind::Below => {
                    if !joined.is_empty() {
                        // The next transcript index follows the page; index-zero
                        // live objects stay after it.
                        sink.insert_page(&name, &page.rows, joined.hi + 1);
                        window.held.hi = joined.hi;
                        window.view = None;
                    }
                }
            }
            window
                .snapshots
                .retain(|shot| matches!(self.cursor, Some(at) if at < shot.as_of));
            for rows in returned_ranges {
                window.snapshots.push(Snapshot { as_of, rows });
            }
            if whole {
                window.joining = open.iter().filter_map(open_row).max();
            }
            if joined.is_empty() {
                // The answer named the row the edge needed absent; mark it only
                // while it is still the edge.
                let edge = match kind {
                    FillKind::Above if window.held.lo > 1 && asked.hi == window.held.lo - 1 => {
                        Some(asked.hi)
                    }
                    FillKind::Below if asked.lo == window.held.hi + 1 => Some(asked.lo),
                    FillKind::Replace if window.held.is_empty() => Some(asked.hi),
                    _ => None,
                };
                if let Some(row) = edge {
                    window.absent.insert(row);
                }
            }
            if window
                .owed
                .is_some_and(|owed| window.held.contains_all(owed))
            {
                window.owed = None;
            }
        }
        self.drain_waiting_rows(&name, sink);
        if whole {
            for event in open {
                // Unfinished parts are open. Whole rows already in the transcript use the numbered path, never an unnumbered drawing.
                if !pending_row(&event) {
                    self.open_part(event, as_of, sink);
                }
            }
        }
        self.judge(buffered, sink);
        true
    }

    /// The rows the stream published while a request was out, judged one by one.
    fn judge(&mut self, buffered: Vec<(u64, Event)>, sink: &mut dyn Sink) {
        for (pos, event) in buffered {
            match row_number(&event) {
                Some(row) => self.show_row_and_drain(pos, row, event, sink),
                None if pending_row(&event) => {}
                None => self.handle_event(event, sink),
            }
        }
    }

    /// The status line: server facts only, never a "current session".
    ///
    /// See `docs/notes/client-lib.md`.
    pub fn refresh(&self, sink: &mut dyn Sink) {
        sink.layout(&self.layout());
        // The outline rides with the layout: an attaching front-end draws it.
        for name in &self.shown {
            if let Some(window) = self.windows.get(name)
                && !window.outline.is_empty()
            {
                sink.outline(name, &window.outline);
            }
        }
        let mut facts = if self.connected && self.draining {
            // Connected and stopping: the one thing the reader cannot work out
            // from silence, said outright.
            "stopping — its turns were interrupted and it is leaving".to_string()
        } else if self.connected {
            format!("{} session(s)", self.sessions.len())
        } else if self.attempts == 0 {
            "offline — connecting…".to_string()
        } else {
            format!("offline — reconnecting (attempt {})", self.attempts)
        };
        for note in [&self.home_note, &self.copy_note].into_iter().flatten() {
            facts.push_str(" | ");
            facts.push_str(note);
        }
        sink.status(&facts);
    }

    /// Records that there is no link, and how many dials have failed since.
    ///
    /// # Invariant
    ///
    /// Answers with the lines that had no answer, so the front-end can give them
    /// back: a command whose link ended first is not a command the server refused.
    /// The report is a row rather than a note, because a note is wiped by the next
    /// dial's status -- "no answer" must stay readable after the window stopped
    /// looking. See `docs/notes/client-lib.md`.
    pub fn set_offline(&mut self, attempts: u32, sink: &mut dyn Sink) -> Vec<String> {
        self.connected = false;
        self.outstanding.clear();
        // A creation and a message still in flight belong to the stream that ended.
        self.new_sessions.clear();
        self.queued.clear();
        let interrupted: Vec<(u64, u64)> =
            self.quiet_reads.drain().map(|(_, value)| value).collect();
        for (request, offset) in interrupted {
            sink.path_chunk(
                request,
                String::new(),
                offset,
                false,
                Some("the server link closed while reading a path".to_string()),
            );
        }
        self.attempts = attempts;
        // Nothing that was in flight will be answered: the stream it was read
        // from is gone, and the next dial starts a new one.
        self.cursor = None;
        for (_, session) in self.quiet_outlines.drain() {
            if let Some(window) = self.windows.get_mut(&session) {
                window.outline_fetched = false;
            }
        }
        for window in self.windows.values_mut() {
            window.fill = None;
            window.snapshots.clear();
        }
        self.refresh(sink);
        let lines: Vec<String> = std::mem::take(&mut self.unconfirmed)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        if !lines.is_empty() {
            self.row(sink, LineKind::Error, &unanswered(&lines));
        }
        lines
    }

    /// Whether the greeting published this name, which is the only list there is.
    pub fn has_command(&self, name: &str) -> bool {
        self.catalog.command(name).is_some()
    }

    /// Runs one command from argv already split into tokens; no grammar here.
    pub fn command(&mut self, tokens: Vec<String>, sink: &mut dyn Sink) -> Submission {
        self.submit_tokens(tokens, sink, Echo::Command)
    }

    /// The listings the completion asked for and has no answer for yet.
    pub fn take_wanted_paths(&self) -> Vec<String> {
        self.catalog.take_wanted()
    }

    /// The sessions whose skills the completion asked for and has no answer for.
    pub fn take_wanted_skills(&self) -> Vec<String> {
        self.catalog.take_wanted_skills()
    }

    /// How many listings have landed; a front-end repaints when this changes.
    pub fn listings_version(&self) -> u64 {
        self.catalog.listings_version()
    }

    /// Asks the server which skills one session can open.
    ///
    /// # Invariant
    ///
    /// The server's walk, never this process's: the content is a checkout the
    /// server owns, and a client that walked its own directories offered skills
    /// that a skill call resolves nowhere. Never echoes the command, for the reason
    /// [`Client::ask_paths`] states.
    pub fn ask_skills(&mut self, session: &str) -> Option<ClientMessage> {
        if !self.connected || self.catalog.command("list_skills").is_none() {
            return None;
        }
        let id = self.next_id();
        let mut args = protocol::Args::new();
        // Nothing named is the server's own directory, which is what a line that
        // names no session resolves against.
        if !session.is_empty() {
            args.insert("session".to_string(), session.to_string());
        }
        self.quiet_skills.insert(id, session.to_string());
        Some(ClientMessage::Command {
            id,
            name: "list_skills".to_string(),
            args,
            skill: None,
        })
    }

    /// Asks the server what one directory holds, for a path being completed; `None`
    /// when there is nothing to ask.
    ///
    /// # Invariant
    ///
    /// One argument, and it names its machine: a `remote://<name>/<path>` is that peer's
    /// directory, a bare one this machine's. Never echoes the command: it is the
    /// front-end's own question, and the operator's last line is not replaced by it.
    pub fn ask_paths(&mut self, path: &str) -> Option<ClientMessage> {
        if !self.connected || self.catalog.command("list_paths").is_none() {
            return None;
        }
        let id = self.next_id();
        let mut args = protocol::Args::new();
        args.insert("path".to_string(), path.to_string());
        self.quiet.insert(id, path.to_string());
        Some(ClientMessage::Command {
            id,
            name: "list_paths".to_string(),
            args,
            skill: None,
        })
    }

    /// Asks for one chunk of `path` through quiet `read_path`, never echoing a row.
    ///
    /// # Invariant
    ///
    /// A returned message has its `(request, offset)` recorded in `quiet_reads`, so
    /// every sent request ends in exactly one `Sink::path_chunk` call.
    pub fn ask_read_path(
        &mut self,
        request: u64,
        path: &str,
        offset: u64,
    ) -> Result<ClientMessage, String> {
        if !self.connected {
            return Err("not connected to a server".to_string());
        }
        if self.catalog.command("read_path").is_none() {
            return Err("this server does not publish read_path".to_string());
        }
        if path.is_empty() {
            return Err("cannot read an empty path".to_string());
        }
        let id = self.next_id();
        if self.quiet_reads.contains_key(&id) {
            return Err("read_path command id collided with an open read".to_string());
        }
        let mut args = protocol::Args::new();
        args.insert("path".to_string(), path.to_string());
        args.insert("offset".to_string(), serde_json::json!(offset));
        self.quiet_reads.insert(id, (request, offset));
        Ok(ClientMessage::Command {
            id,
            name: "read_path".to_string(),
            args,
            skill: None,
        })
    }

    /// Brings one window's run to its viewport, as one interval change at a time.
    ///
    /// # Invariant
    ///
    /// The interval changes only by the delta handed to the window. `keep_rows`
    /// bounds it without cutting the viewport. One missing range is asked at a
    /// time; a row already held is never asked for, and an empty run is sized by
    /// the pane's height alone. A refused side is skipped, never holding the other
    /// back. See `docs/notes/client-lib.md`.
    pub fn update(
        &mut self,
        name: &str,
        room: usize,
        keep_rows: usize,
        sink: &mut dyn Sink,
    ) -> Option<ClientMessage> {
        let (view, held, joining) = {
            let window = self.windows.get(name)?;
            (window.view, window.held, window.joining)
        };
        if self.waiting(name) {
            return None;
        }
        if let Some(window) = self.windows.get(name)
            && window.blocked
        {
            return None;
        }
        // A jump asks a page starting at its row; the placement follows the fill.
        if let Some(jump) = self.windows.get(name).and_then(|window| window.jump) {
            let server = self.transcript_of(name).unwrap_or(jump);
            let room = room.max(1) as i64;
            let target = Interval::span(jump, (jump + room - 1).min(server.max(jump)));
            let held = self
                .windows
                .get(name)
                .map(|window| window.held)
                .unwrap_or_default();
            if held.contains_all(target) {
                sink.jump(name, jump);
                if let Some(window) = self.windows.get_mut(name) {
                    window.jump = None;
                }
                return None;
            }
            return self.begin_fill(name, target, FillKind::Replace);
        }
        if let Some(owed) = self.windows.get(name).and_then(|window| window.owed) {
            if held.contains_all(owed) {
                if let Some(window) = self.windows.get_mut(name) {
                    window.owed = None;
                }
            } else {
                let (rows, kind) = match held.is_empty() {
                    true => (owed, FillKind::Replace),
                    false if owed.lo < held.lo => {
                        (Interval::span(owed.lo, held.lo - 1), FillKind::Above)
                    }
                    false => (Interval::span(held.hi + 1, owed.hi), FillKind::Below),
                };
                // A refused owed range is not the only missing side: ask the target.
                if let Some(message) = self.begin_fill(name, rows, kind) {
                    return Some(message);
                }
            }
        }
        let server = self.transcript_of(name)?;
        let room = room.max(1) as i64;
        let mut target = match held.is_empty() {
            // An empty run has no ordinal to report: the tail is all this height reads.
            true => Interval::span((server - room + 1).max(1), server),
            // Any other target is measured in the run's ordinals, which only the
            // front-end's report states.
            false => target_of(view?, held, server, room, keep_rows as i64),
        };
        // At the run's top no older ordinal can report the next page.
        // Extend the target before the next wheel is clamped.
        if let Some(view) = view
            && !held.is_empty()
            && view.first == 0
            && held.lo > 1
        {
            let above = target.lo.saturating_sub(room).max(1);
            target = Interval::span(above.min(target.lo), target.hi);
        }
        if target.is_empty() {
            return None;
        }
        let window = self.windows.get_mut(name)?;
        if !held.is_empty() {
            let above = target.lo.saturating_sub(held.lo).max(0) as usize;
            // A row still being written is not in the interval, so it cannot be
            // counted among the objects taken from its end.
            let below = if joining.is_some() {
                0
            } else {
                held.hi.saturating_sub(target.hi).max(0) as usize
            };
            if above > 0 || below > 0 {
                let lo = held.lo + above as i64;
                let hi = held.hi - below as i64;
                sink.trim(name, lo, hi);
                window.held = Interval::span(lo, hi);
                window.view = None;
            }
        }
        let held = window.held;
        if held.is_empty() {
            return self.begin_fill(name, target, FillKind::Replace);
        }
        if target.lo < held.lo
            && let Some(message) = self.begin_fill(
                name,
                Interval::span(target.lo, held.lo - 1),
                FillKind::Above,
            )
        {
            return Some(message);
        }
        if joining.is_none()
            && target.hi > held.hi
            && let Some(message) = self.begin_fill(
                name,
                Interval::span(held.hi + 1, target.hi),
                FillKind::Below,
            )
        {
            return Some(message);
        }
        None
    }

    /// Whether a request for this window is already on its way.
    pub fn waiting(&self, name: &str) -> bool {
        self.windows
            .get(name)
            .is_some_and(|window| window.fill.is_some())
    }

    /// Records what the operator can see, counted inside the run rather than by row.
    ///
    /// # Invariant
    ///
    /// A fact about the drawing, not a second interval: `first` and `last` name the
    /// run's first and last visible objects, and only `update` turns that into an
    /// index interval. The run never tells the client which rows it holds.
    ///
    /// A restored layout may report before its greeting creates the window; keep
    /// that viewport for `stamp_server` to fill.
    pub fn note_view(&mut self, name: &str, first: usize, last: usize, follows: bool) {
        let window = self.windows.entry(name.to_string()).or_default();
        window.view = Some(View {
            first,
            last,
            follows,
        });
    }

    /// Forgets a session's rows in the copy, and its window with them.
    fn forget_copy(&mut self, name: &str) {
        self.flush_store_rows();
        let Some(store) = self.store.as_ref() else {
            return;
        };
        if let Some((id, _)) = store.session_by_name(name) {
            if let Err(error) = store.remove_session(id) {
                eprintln!("client state copy remove failed: {error}");
            }
        }
    }

    /// Sends one `get_trajectory` request and remembers the interval it will change.
    ///
    /// # Invariant
    ///
    /// A range whose joining row an empty answer already named absent is refused:
    /// one ask at a time, and the mark outlives any other fill, because answering
    /// a different range says nothing about this one.
    fn begin_fill(&mut self, name: &str, rows: Interval, kind: FillKind) -> Option<ClientMessage> {
        if !self.connected || self.catalog.command("get_trajectory").is_none() {
            return None;
        }
        self.transcript_of(name)?;
        let edge = match kind {
            FillKind::Above | FillKind::Replace => rows.hi,
            FillKind::Below => rows.lo,
        };
        // The row this fill joins through is not one an empty answer named absent.
        if self
            .windows
            .get(name)
            .is_some_and(|window| window.absent.contains(&edge))
        {
            return None;
        }
        let id = self.next_id();
        let mut args = protocol::Args::new();
        args.insert("range".to_string(), format!("{}:{}", rows.lo, rows.hi));
        args.insert("session".to_string(), name.to_string());
        args.insert("replay".to_string(), "true".to_string());
        let window = self.windows.entry(name.to_string()).or_default();
        window.fill = Some(Fill {
            id,
            kind,
            asked: rows,
            open: Vec::new(),
            buffered: Vec::new(),
        });
        Some(ClientMessage::Command {
            id,
            name: "get_trajectory".to_string(),
            args,
            skill: None,
        })
    }

    /// What a new session can be asked for: the roster, what each model takes, and
    /// where it could work.
    pub fn choices(&self) -> crate::render_wire::Choices {
        crate::render_wire::Choices {
            models: self.catalog.model_choices(),
            default_model: self.catalog.default_model(),
            cwds: self.catalog.cwd_choices(),
        }
    }

    /// Asks for a session with these settings; its skills context follows acceptance.
    ///
    /// # Invariant
    ///
    /// One door: the settings go into `new_session`'s own `config`, so the model,
    /// the level, the directory and the name are checked by the command that creates
    /// sessions and by nothing here. The context message is not sent from here --
    /// only a session the server accepted owes one. See `docs/notes/client-lib.md`.
    pub fn start_session(
        &mut self,
        name: &str,
        model: Option<&str>,
        thinking: Option<&str>,
        cwd: Option<&str>,
        skills: Vec<String>,
        sink: &mut dyn Sink,
    ) -> Option<ClientMessage> {
        if !self.connected {
            sink.note(
                LineKind::Error,
                "not connected to the server, so no session was created",
            );
            return None;
        }
        if self.catalog.command("new_session").is_none() {
            sink.note(
                LineKind::Error,
                "this server publishes no new_session, so no session was created",
            );
            return None;
        }
        let mut model_config = serde_json::Map::new();
        if let Some(model) = model {
            model_config.insert("model".to_string(), serde_json::json!(model));
        }
        if let Some(thinking) = thinking {
            model_config.insert("thinking".to_string(), serde_json::json!(thinking));
        }
        let mut config = serde_json::Map::new();
        if !model_config.is_empty() {
            config.insert(
                "model_config".to_string(),
                serde_json::Value::Object(model_config),
            );
        }
        // A stated directory is `workspace.cwd`; `None` writes no key, so the session
        // starts where the server runs.
        if let Some(cwd) = cwd {
            let mut workspace = serde_json::Map::new();
            workspace.insert("cwd".to_string(), serde_json::json!(cwd));
            config.insert(
                "workspace".to_string(),
                serde_json::Value::Object(workspace),
            );
        }
        let mut args = protocol::Args::new();
        args.insert("id".to_string(), name.to_string());
        args.insert("config".to_string(), serde_json::Value::Object(config));
        let id = self.next_id();
        self.new_sessions.insert(id, (name.to_string(), skills));
        Some(ClientMessage::Command {
            id,
            name: "new_session".to_string(),
            args,
            skill: None,
        })
    }

    /// Writes the named skills' references into the new session's first message.
    ///
    /// # Invariant
    ///
    /// The message is those references alone, one per line, spelled through
    /// [`protocol::Reference`]: what a session's index reads is the harness's
    /// spelling and never a client's.
    fn queue_skills_context(&mut self, name: &str, skills: &[String]) {
        if skills.is_empty() {
            return;
        }
        let message: Vec<String> = skills
            .iter()
            .map(|skill| format!("{}{skill})", protocol::Reference::Skill.prefix()))
            .collect();
        let session_argument = self
            .catalog
            .command("send_message")
            .and_then(|spec| {
                spec.args
                    .iter()
                    .find(|argument| argument.kind.as_deref() == Some("session"))
                    .map(|argument| argument.name.clone())
            })
            .unwrap_or_else(|| "session".to_string());
        let mut args = protocol::Args::new();
        args.insert("message".to_string(), message.join("\n"));
        args.insert(session_argument, name.to_string());
        args.insert("continue".to_string(), false);
        let id = self.next_id();
        self.queued.push(ClientMessage::Command {
            id,
            name: "send_message".to_string(),
            args,
            skill: None,
        });
    }

    /// The messages this client owes the server, drained once.
    pub fn take_queued(&mut self) -> Vec<ClientMessage> {
        std::mem::take(&mut self.queued)
    }

    /// Sends one line of prose: SPEC's UI expands it to `send_message`.
    ///
    /// # Invariant
    ///
    /// The session arrives from the front-end, which is where the sticky
    ///
    /// # Invariant
    ///
    /// The session arrives from the front-end, which is where the sticky
    /// `session` entry lives: this layer holds no client state, so it takes the
    /// address it is given and echoes the text, not the command it becomes.
    pub fn message(&mut self, text: &str, session: &str, sink: &mut dyn Sink) -> Submission {
        let spec = self.catalog.command("send_message");
        let name = spec
            .as_ref()
            .and_then(|spec| {
                spec.args
                    .iter()
                    .find(|a| a.kind.as_deref() == Some("session"))
                    .map(|a| a.name.clone())
            })
            .unwrap_or_else(|| "name".to_string());
        let mut args = protocol::Args::new();
        args.insert("message".to_string(), text.to_string());
        args.insert(name.clone(), session.to_string());
        let echo = format!(
            "send_message{}",
            render_args(&args, self.catalog.command("send_message").as_ref())
        );
        self.row(sink, LineKind::Command, &echo);
        self.submit_tokens(
            vec![
                "send_message".to_string(),
                "--message".to_string(),
                text.to_string(),
                format!("--{name}"),
                session.to_string(),
            ],
            sink,
            Echo::Message(text),
        )
    }

    /// The one path both entries take. `echo` only changes what is shown.
    fn submit_tokens(
        &mut self,
        tokens: Vec<String>,
        sink: &mut dyn Sink,
        echo: Echo<'_>,
    ) -> Submission {
        let Some(head) = tokens.first().cloned() else {
            return Submission::Rejected;
        };

        // Offline, the applied catalog is stale: say so, and leave client
        // commands alone.
        if !self.connected {
            self.row(
                sink,
                LineKind::Error,
                &format!("{head}: not connected to the server, nothing was sent"),
            );
            return Submission::Offline;
        }

        let Some(spec) = self.catalog.command(&head) else {
            // `/name` and a Git Bash-rewritten path get the line that was
            // meant. See `docs/notes/client-lib.md`.
            if head.contains('/') || head.contains('\\') {
                let tail = match head.rfind(['/', '\\']) {
                    Some(at) => &head[at + 1..],
                    None => head.as_str(),
                };
                let name = tail.split_whitespace().next().unwrap_or_default();
                // Whatever followed the name, in either shape.
                let mut rest = tail[name.len()..].trim().to_string();
                if tokens.len() > 1 {
                    if !rest.is_empty() {
                        rest.push(' ');
                    }
                    rest.push_str(&tokens[1..].join(" "));
                }
                if self.catalog.command(name).is_some() {
                    self.row(
                        sink,
                        LineKind::Error,
                        &format!(
                            "`{head}` is not a command name: it ends in `{name}`, and a `/` \
                             line is the interactive input line's syntax (on Windows, Git Bash \
                             also rewrites a leading `/` into a path before this program runs). \
                             From a command line, say the command outright: `gongga {name}{rest}`",
                            rest = if rest.is_empty() {
                                String::new()
                            } else {
                                format!(" {rest}")
                            }
                        ),
                    );
                    return Submission::Rejected;
                }
            }
            self.unknown_command(&head, sink);
            return Submission::Rejected;
        };

        // Validation by the published spec; `remote` picks the path. A
        // token it does not name is a typo, said before sending.
        let args = match parse_args(&tokens[1..], Some(&spec)) {
            Ok(a) => a,
            Err(e) => {
                self.row(sink, LineKind::Error, &e.to_string());
                return Submission::Rejected;
            }
        };
        let typed = match &echo {
            Echo::Command => format!("/{}", tokens.join(" ")),
            Echo::Message(text) => (*text).to_string(),
        };
        self.dispatch_command(head, spec, args, typed, sink)
    }

    /// Sends a command whose arguments are already bound: refuses a missing one,
    /// echoes the line, and hands it to the link.
    ///
    /// # Invariant
    ///
    /// The arguments arrive bound -- by the flag parser or by the one JSON object
    /// -- so this is the one place both spellings are validated and sent, and the
    /// echo is the operator's own text, not a re-derivation of it.
    fn dispatch_command(
        &mut self,
        head: String,
        spec: protocol::CommandSpec,
        args: protocol::Args,
        typed: String,
        sink: &mut dyn Sink,
    ) -> Submission {
        let missing: Vec<&str> = spec
            .args
            .iter()
            .filter(|a| a.required && !args.contains_key(&a.name))
            .map(|a| a.name.as_str())
            .collect();
        if !missing.is_empty() {
            // The window the error belongs to is the session the command names.
            let _session = spec
                .args
                .iter()
                .find(|a| a.kind.as_deref() == Some("session"))
                .and_then(|a| args.word(&a.name));
            self.show_command(sink, &head, &args);
            self.answer(
                LineKind::Error,
                &format!(
                    "{head} is missing required argument(s): {}; it takes {}",
                    missing.join(", "),
                    crate::commands::signature(Some(&spec)),
                ),
                sink,
            );
            return Submission::Rejected;
        }
        // SPEC's `Cmd.skill`: what the call stated wins; the row's skill is the default.
        let mut args = args;
        let skill = args
            .remove("skill")
            .and_then(|value| value.as_str().map(str::to_string))
            .or_else(|| spec.skill.clone());
        self.send_command(head, args, skill, typed)
    }

    /// Submits a skill path parsed from the JSON form.
    ///
    /// # Invariant
    ///
    /// The path is client spelling only: SPEC's wire names the function in `name`
    /// and its skill in `skill`. A published row supplies validation and sticky
    /// completion; an unpublished function still reaches the server's one skill
    /// resolver, which is the authority on whether the package exists.
    pub fn submit_skill_command(
        &mut self,
        skill: String,
        function: String,
        args: protocol::Args,
        typed: String,
        sink: &mut dyn Sink,
    ) -> Submission {
        if !self.connected {
            self.row(
                sink,
                LineKind::Error,
                &format!(
                    "skills/{skill}/{function}: not connected to the server, nothing was sent"
                ),
            );
            return Submission::Offline;
        }
        if let Some(spec) = self
            .catalog
            .commands()
            .into_iter()
            .find(|spec| spec.skill.as_deref() == Some(skill.as_str()) && spec.name == function)
        {
            return self.dispatch_command(function, spec, args, typed, sink);
        }
        self.send_command(function, args, Some(skill), typed)
    }

    /// Sends one already-bound command and remembers the operator's spelling.
    fn send_command(
        &mut self,
        name: String,
        args: protocol::Args,
        skill: Option<String>,
        typed: String,
    ) -> Submission {
        let id = self.next_id();
        self.unconfirmed.push((id, typed));
        Submission::Send(ClientMessage::Command {
            id,
            name,
            args,
            skill,
        })
    }

    /// Submits a command parsed from the JSON form: its arguments are already
    /// bound, so only the published spec is consulted.
    pub fn submit_command(
        &mut self,
        name: String,
        args: protocol::Args,
        typed: String,
        sink: &mut dyn Sink,
    ) -> Submission {
        if !self.connected {
            self.row(
                sink,
                LineKind::Error,
                &format!("{name}: not connected to the server, nothing was sent"),
            );
            return Submission::Offline;
        }
        let Some(spec) = self.catalog.command(&name) else {
            self.unknown_command(&name, sink);
            return Submission::Rejected;
        };
        self.dispatch_command(name, spec, args, typed, sink)
    }

    /// Says a command is not one this server publishes, and what it does publish.
    fn unknown_command(&mut self, head: &str, sink: &mut dyn Sink) {
        let known: Vec<String> = self
            .catalog
            .commands()
            .iter()
            .map(|c| c.name.clone())
            .collect();
        // No greeting yet means no list: the server owns it.
        let why = if known.is_empty() {
            "the command list comes from the server and it has not sent one yet: \
             connect, then ask again"
                .to_string()
        } else {
            format!("this server publishes: {}", known.join(", "))
        };
        self.row(
            sink,
            LineKind::Error,
            &format!("unknown command {head:?}; {why}"),
        );
    }

    /// Forgets a command that never left this process: nothing was sent, so there
    /// is nothing the server could answer.
    pub fn never_sent(&mut self, msg: &ClientMessage) {
        if let ClientMessage::Command { id, .. } = msg {
            self.unconfirmed.retain(|(other, _)| other != id);
            // A request never sent is not in flight: left set, it never settles.
            for window in self.windows.values_mut() {
                if window.fill.as_ref().is_some_and(|fill| fill.id == *id) {
                    window.fill = None;
                }
            }
        }
    }

    /// Applies one operation: the API a window's gestures use.
    ///
    /// # Invariant
    ///
    /// Only the gesture the server answers is here: a window's own state -- which
    /// session is sticky, which are drawn -- is the window's, and asking this
    /// layer to change it would be a second owner of one fact.
    pub fn apply(&mut self, operation: protocol::Operation, sink: &mut dyn Sink) -> Submission {
        let _ = sink;
        match operation {
            protocol::Operation::DeleteSession { .. }
            | protocol::Operation::MarkNode { .. }
            | protocol::Operation::MarkPath { .. } => {
                let id = self.next_id();
                Submission::Send(ClientMessage::Operation { id, operation })
            }
            protocol::Operation::StickySession { .. }
            | protocol::Operation::RenderSession { .. }
            | protocol::Operation::SelectSession { .. }
            | protocol::Operation::JumpToNode { .. }
            | protocol::Operation::ToggleOutline => Submission::Local,
        }
    }

    /// The session a command names, when the catalog says it names one.
    ///
    /// # Invariant
    ///
    /// The kind is the catalog's, not the argument's name: `set_session --name`
    /// and `get_trajectory --session` bind different names to one idea, and only
    /// the kind says which is the session. A client command names none:
    /// `set_render_session` has a session argument, but says whether that
    /// session is drawn -- following it would undo what it says.
    /// See `docs/notes/client-lib.md`.
    pub fn session_named<'a>(&self, name: &str, args: &'a protocol::Args) -> Option<&'a str> {
        let spec = self.catalog.command(name)?;
        if spec.target != protocol::CommandTarget::Server {
            return None;
        }
        let name = spec
            .args
            .iter()
            .find(|a| a.kind.as_deref() == Some("session"))
            .map(|a| a.name.clone())?;
        args.word(&name)
    }
}

/// SPEC's `full` pane title: the measurements, then what the session runs on.
///
/// # Invariant
///
/// Each figure carries SPEC's unit, and one nobody measured is left out rather than
/// shown as zero: `ctx 0` reads as an empty context, not a request that never
/// happened. See `docs/notes/client-lib.md`.
/// Whether a session's row column is already drawn by a field of `SessionInfo`.
fn drawn_by_a_field(key: &str) -> bool {
    matches!(
        key,
        "id" | "name"
            | "status"
            | "created_at"
            | "updated_at"
            | "ended_at"
            | "messages"
            | "cwd"
            | "remote"
            | "model"
            | "model_name"
            | "thinking_effort"
            | "context_limit"
            | "context_tokens"
            | "cached_tokens"
            | "tps"
            | "ttft_ms"
            | "context_generation"
            | "monitor_index"
            | "target"
            | "cache_keepalive"
            | "cache_tier"
            | "mode"
            | "live_compact"
            | "live_compact_enabled"
            | "live_compact_interval_tokens"
            | "live_compact_mode"
            | "live_compact_interval_effective"
            | "goal"
    )
}

fn title_note(session: &protocol::SessionInfo) -> String {
    let usage = &session.usage;
    // A folded header shows current spending first, then what the session is doing, then what it is.
    let mut parts: Vec<String> = Vec::new();
    if usage.context_tokens > 0 {
        parts.push(format!("ctx {}", usage.context_tokens));
        // SPEC says the share, so the client does the division, not the reader.
        if let Some(cached) = usage.cached_tokens {
            parts.push(format!(
                "cached {}%",
                cached.saturating_mul(100) / usage.tape_tokens.unwrap_or(usage.context_tokens)
            ));
        }
    }
    if let Some(tps) = usage.tps {
        parts.push(format!("tps {tps:.1}"));
    }
    if let Some(ms) = usage.ttft_ms {
        parts.push(match ms {
            0..1000 => format!("ttft {ms}ms"),
            _ => format!("ttft {:.1}s", ms as f64 / 1000.0),
        });
    }
    parts.push(
        match session.status {
            protocol::SessionStatus::Idle => "idle",
            protocol::SessionStatus::Running => "running",
            protocol::SessionStatus::Wait => "wait",
            protocol::SessionStatus::Error => "error",
        }
        .to_string(),
    );
    if let Some(model) = &session.model {
        parts.push(model.clone());
    }
    if let Some(level) = &session.thinking_effort {
        parts.push(level.clone());
    }
    if let Some(percent) = session.context_limit {
        // `off` is the one share a number cannot say: SPEC's `0` is the notice
        // switched off, not a share of zero.
        parts.push(match percent {
            0 => "limit off".to_string(),
            percent => format!("limit {percent}%"),
        });
    }
    if !session.cwd.is_empty() {
        parts.push(session.cwd.clone());
    }
    if let Some(remote) = &session.remote {
        parts.push(format!("remote {remote}"));
    }
    // SPEC's `worktree`: three states, because a fourth cannot happen.
    if let Some(worktree) = &session.worktree {
        parts.push(format!(
            "worktree {}",
            match (worktree.merged, worktree.changed) {
                (true, false) => "merged".to_string(),
                (true, true) => "merged, changed".to_string(),
                (false, _) => "unmerged".to_string(),
            }
        ));
    }
    parts.push(format!(
        "dream {}",
        if session.dream { "on" } else { "off" }
    ));
    if let Some(tier) = &session.cache_tier {
        parts.push(format!("tier {tier}"));
    }
    if let Some(mode) = &session.mode {
        parts.push(format!("mode {mode}"));
    }
    if let Some(goal) = &session.goal {
        parts.push(format!("goal {goal}"));
    }
    if let Some(live) = &session.live_compact {
        let mut said: Vec<String> = Vec::new();
        if let Some(enabled) = live.enabled {
            said.push(if enabled { "on" } else { "off" }.to_string());
        }
        if let Some(tokens) = live.interval_tokens {
            said.push(format!("every {tokens}"));
        }
        if let Some(mode) = &live.mode {
            said.push(mode.clone());
        }
        if !said.is_empty() {
            parts.push(format!("live_compact {}", said.join(" ")));
        }
    }
    // Whatever else the row holds is drawn by column name, so a migration needs no
    // second edit; the four above are left out.
    for (key, value) in &session.state {
        if drawn_by_a_field(key) || value.is_null() {
            continue;
        }
        let said = match value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        parts.push(format!("{key} {said}"));
    }
    parts.push(format!("{} messages", session.messages));
    parts.push(format!("index {}", session.transcript));
    parts.join(" · ")
}

/// The transcript row an event is written as, when the event states one.
///
/// # Invariant
///
/// The copy of a window is kept in transcript rows, the same numbers `get_trajectory`
/// answers with and a front-end reports back: `sync.expected`, `Actual` and the
/// refills all speak them. The position a published event carries is the stream's
/// own counter -- "what did this client miss" -- and is never a row.
fn row_number(event: &Event) -> Option<i64> {
    match event {
        Event::Response(e) if e.index > 0 => Some(e.index),
        Event::ToolCall(e) if e.index > 0 => Some(e.index),
        Event::ToolAnswer(e) if e.index > 0 => Some(e.index),
        Event::Log {
            index: Some(index), ..
        } if *index > 0 => Some(*index),
        _ => None,
    }
}

/// Whether a refill's answer already carries this event.
///
/// # Invariant
///
/// Only the kinds `get_trajectory --replay true` replays: the rows a window drew, the
/// parts still streaming under them, and where the transcript ends (`last_index`). A
/// session row, a status, a usage reading and a deletion are no part of a
/// transcript, so an answer never carries them -- and dropping one because it was
/// numbered before the answer would lose it for good.
fn row_of(event: &Event) -> bool {
    matches!(
        event,
        Event::Response(_)
            | Event::ToolCall(_)
            | Event::ToolAnswer(_)
            | Event::Log { index: Some(_), .. }
    )
}

/// The interval the viewport asks for: a page of margin at each end, with the
/// viewport itself never cut.
///
/// # Invariant
///
/// `keep_rows` bounds the interval, not the drawing: when the viewport is larger
/// than the bound, the viewport is the whole interval. Otherwise the room the
/// bound leaves is split between the ends.
fn target_of(view: View, held: Interval, server: i64, room: i64, keep_rows: i64) -> Interval {
    let top = (held.lo + view.first as i64).clamp(held.lo, held.hi);
    let bottom = (held.lo + view.last as i64).clamp(held.lo, held.hi);
    let margin = room.saturating_mul(2);
    let desired_above = top.saturating_sub(margin).max(1);
    let desired_below = match view.follows {
        true => server.max(bottom),
        false => bottom.saturating_add(margin).min(server.max(bottom)),
    };
    if desired_below - desired_above + 1 <= keep_rows {
        return Interval::span(desired_above, desired_below);
    }
    let viewport = bottom - top + 1;
    if keep_rows <= viewport {
        return Interval::span(top, bottom);
    }
    let spare = keep_rows - viewport;
    let above = (top - desired_above).min(spare / 2);
    let mut below = (desired_below - bottom).min(spare - above);
    let above = above + (spare - above - below).min(top - desired_above - above);
    below += (spare - above - below).min(desired_below - bottom - below);
    Interval::span(top - above, bottom + below)
}

/// The returned rows that can join `held` without crossing a missing index.
fn joinable_rows(mut rows: Vec<(i64, Event)>, kind: FillKind, held: Interval) -> Vec<(i64, Event)> {
    if rows.is_empty() {
        return rows;
    }
    match kind {
        FillKind::Above if rows.last().map(|(row, _)| *row) != Some(held.lo - 1) => {
            return Vec::new();
        }
        FillKind::Below if rows.first().map(|(row, _)| *row) != Some(held.hi + 1) => {
            return Vec::new();
        }
        _ => {}
    }
    match kind {
        FillKind::Below => {
            let mut end = 1;
            while end < rows.len() && rows[end].0 == rows[end - 1].0 + 1 {
                end += 1;
            }
            rows.truncate(end);
        }
        FillKind::Replace | FillKind::Above => {
            let mut start = 0;
            for index in 1..rows.len() {
                if rows[index].0 != rows[index - 1].0 + 1 {
                    start = index;
                }
            }
            rows.drain(..start);
        }
    }
    rows
}

/// Whether a live event is a whole row whose number the following transcript
/// announcement will state.
fn pending_row(event: &Event) -> bool {
    match event {
        Event::Response(e) => matches!(e.part, ResponsePart::Input | ResponsePart::Inject),
        Event::ToolAnswer(e) => e.done,
        _ => false,
    }
}

/// Gives one such row the number its announcement states.
fn set_row(event: &mut Event, row: i64) {
    match event {
        Event::Response(e) => e.index = row,
        Event::ToolAnswer(e) => e.index = row,
        _ => {}
    }
}

/// The last chunk of a row: the row is complete and joins the interval here.
fn row_done(event: &Event) -> bool {
    match event {
        Event::Response(e) => e.done,
        Event::ToolCall(_) => true,
        Event::ToolAnswer(e) => e.done || e.head.is_some(),
        _ => true,
    }
}

/// The row an unfinished part says it will become.
fn open_row(event: &Event) -> Option<i64> {
    match event {
        Event::Response(e) if e.index > 0 => Some(e.index),
        _ => None,
    }
}

/// The block key one streamed part is drawn under.
///
/// # Invariant
///
/// A block belongs to the row its item is written as: the provider reuses `item_id`,
/// and a row number is handed out once. The row's own index is used, nothing minted:
/// a block and its rebuilt page must agree. See `docs/notes/client-lib.md`.
fn part_key(e: &ResponseEvent) -> String {
    match (&e.call_id, e.part) {
        (Some(call_id), ResponsePart::ToolCall) => format!("c:{call_id}"),
        _ if e.index > 0 => format!("row:{}", e.index),
        _ if !e.item_id.is_empty() => format!("item:{}:{}:{}", e.turn, e.step, e.item_id),
        _ => format!("{}:{}:{:?}", e.turn, e.step, e.part),
    }
}

/// The kind and label one streamed part is drawn as.
fn part_style(part: ResponsePart) -> (LineKind, &'static str) {
    match part {
        // No label: the kind's colour (dim italic) already says this is the
        // model thinking, and the label was the word twice.
        ResponsePart::Reasoning => (LineKind::Reasoning, ""),
        // No label: the colour says a tool ran. Only a provider's own call
        // streams now; our tools' calls arrive whole.
        ResponsePart::ToolCall => (LineKind::ToolCall, ""),
        // Kept: it shares the tool call's colour, so the word is the only
        // thing saying who ran it.
        ResponsePart::Activity => (LineKind::ToolCall, "provider: "),
        ResponsePart::Output => (LineKind::Assistant, ""),
        // Handled as an operator line; the block path never sees one.
        ResponsePart::Input | ResponsePart::Inject => (LineKind::User, ""),
    }
}

/// The session list's order: the turn that ended last comes first.
///
/// # Invariant
///
/// One key, spelled the way `Store::list_sessions` spells it: `ended_at`, or
/// `created_at` for a session that has not finished a turn, newest first, with
/// `name` breaking the tie. Both sides compute it from the same published
/// numbers, so a row that arrived as a delta lands where the server would have
/// put it. See `docs/notes/server-store.md`.
fn newest_turn_first(a: &SessionInfo, b: &SessionInfo) -> std::cmp::Ordering {
    let ended = |row: &SessionInfo| row.ended_at.unwrap_or(row.created_at);
    ended(b).cmp(&ended(a)).then_with(|| b.name.cmp(&a.name))
}

/// An LLM reset as `MM-DD HH:MM` in the front-end machine's local zone.
///
/// # Invariant
///
/// The wire stamp is an absolute ISO 8601 instant; the zone is applied only at
/// display time. A stamp without an explicit offset names no instant and stays
/// unstated rather than being guessed as UTC. See `docs/notes/tui-render.md`.
fn short_reset(stamp: &str) -> Option<String> {
    let instant =
        time::OffsetDateTime::parse(stamp.trim(), &time::format_description::well_known::Rfc3339)
            .ok()?;
    let offset = time::UtcOffset::local_offset_at(instant).ok()?;
    let local = instant.to_offset(offset);
    Some(format!(
        "{:02}-{:02} {:02}:{:02}",
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
    ))
}

/// One of SPEC's `active_quota` rows: the provider, then the figures it reported.
///
/// # Invariant
///
/// The label is the name SPEC gives each figure -- `month`, `week`, `5h`,
/// `credit`, `money` -- and one the provider did not report is left out rather
/// than shown as zero. See `docs/notes/client-lib.md`.
fn quota_row(quota: &protocol::Quota) -> QuotaRow {
    let mut parts: Vec<String> = Vec::new();
    for (label, share, resets_at) in [
        (
            "month",
            quota.month_percent,
            quota.month_resets_at.as_deref(),
        ),
        ("week", quota.week_percent, quota.week_resets_at.as_deref()),
        (
            "5h",
            quota.five_hour_percent,
            quota.five_hour_resets_at.as_deref(),
        ),
    ] {
        if let Some(share) = share {
            let mut text = format!("{label} {share:.0}%");
            if let Some(stamp) = resets_at.and_then(short_reset) {
                text.push_str(&format!(" [{stamp}]"));
            }
            parts.push(text);
        }
    }
    if let Some(credit) = quota.credit {
        parts.push(format!("credit {}", amount(credit)));
    }
    if let Some(money) = quota.money {
        parts.push(format!("money {}{}", quota.currency, amount(money)));
    }
    if let Some(note) = &quota.note {
        parts.push(note.clone());
    }
    let text = if parts.is_empty() {
        quota.provider.clone()
    } else {
        format!("{} · {}", quota.provider, parts.join(" · "))
    };
    // A row naming only its provider and a complaint is a failure to read;
    // figures make it a fact.
    let kind = match (&quota.note, parts.len()) {
        (Some(_), 1) => LineKind::Error,
        _ => LineKind::System,
    };
    QuotaRow {
        provider: quota.provider.clone(),
        request: quota.request,
        text,
        kind,
    }
}

/// A money or credit figure: two decimals when the cents matter, none when the
/// provider reports a whole count.
fn amount(value: f64) -> String {
    if (value.fract()).abs() < f64::EPSILON {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

// Front-ends

/// One open link: the two halves of the channel, kept together because a link
/// is either wholly there or wholly gone.
pub struct Link {
    sink: protocol::ChannelSink,
    stream: protocol::ChannelStream,
}

impl Link {
    /// Hands one message to the channel task.
    pub async fn send(&self, msg: ClientMessage) -> anyhow::Result<()> {
        let bytes = encode_client(&msg)?;
        self.sink.send(bytes).await.map_err(|e| anyhow!("{e}"))
    }

    /// Next datagram, or `None` when the link ended.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.stream.recv().await
    }

    /// One that has already arrived, without waiting.
    pub fn try_recv(&mut self) -> Option<Vec<u8>> {
        self.stream.try_recv()
    }

    /// Best-effort goodbye, so the server can drop this connection now.
    pub async fn goodbye(&self) {
        let _ = self.send(ClientMessage::Bye).await;
    }

    /// Stops the server as `cancel` does, and answers whether it heard.
    ///
    /// # Invariant
    ///
    /// SPEC's stop, not a kill: a kill loses the work `cancel` stores for the next
    /// start. What it leaves is the canceled flag `cancel` raises on every
    /// session whose turn it cut, and the next start continues those -- so a window
    /// on its way out, or a window taking the home over, does not end the work it
    /// was watching.
    ///
    /// # Invariant
    ///
    /// No `keep_alive` is asked: SPEC's default ends every channel with the
    /// server. See `docs/notes/client-lib.md`.
    ///
    /// The answer is what makes it a stop and not a wish -- `send` only queues,
    /// and a window asking on its way out is one statement away from dropping the
    /// runtime that would write it. See `docs/notes/client-lib.md`.
    pub async fn cancel(&mut self) -> bool {
        let asked = self
            .send(ClientMessage::Command {
                id: CANCEL_ID,
                name: "cancel".to_string(),
                args: Default::default(),
                skill: None,
            })
            .await;
        if asked.is_err() {
            return false;
        }
        while let Some(bytes) = self.recv().await {
            if let Ok(ServerMessage::Event {
                event: Event::CmdResult { id, .. },
                ..
            }) = decode_server(&bytes)
                && id == CANCEL_ID
            {
                return true;
            }
        }
        false
    }
}

/// The id a way-out's `cancel` carries: nothing else is outstanding on a link
/// that is closing.
const CANCEL_ID: u64 = u64::MAX;

/// Runs one command line, with the runtime each command needs.
///
/// # Invariant
///
/// `serve` is decided before a runtime exists: it leaves nothing of the client
/// behind, and the server builds the runtime it wants to be stopped in.
pub fn main(args: Args) -> anyhow::Result<()> {
    if let Some(Sub::Cmd(tokens)) = &args.command
        && tokens.first().map(String::as_str) == Some("serve")
    {
        return crate::server::serve(&args, &tokens[1..]);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        match &args.command {
            None => list_commands(&args).await,
            Some(Sub::Cmd(command)) => run(&args, command).await,
        }
    })
}

/// What a command row says about lines the server never answered.
///
/// # Invariant
///
/// "No answer" and not "not stored": the datagram may have arrived before the
/// link died, and the client cannot tell. It says what it knows, and the operator
/// decides whether to send the line again.
fn unanswered(lines: &[String]) -> String {
    match lines {
        [only] => format!("no answer for {only} -- the server never said it had it"),
        [_, _, ..] => format!("no answer for {} lines: {}", lines.len(), lines.join(" | ")),
        [] => String::new(),
    }
}

/// An address a client is asked to dial: `--ip` (localhost by default), `--port`.
///
/// # Invariant
///
/// The default is `127.0.0.1`, not the name `localhost`: that is what `serve`
/// binds, and this platform resolves `localhost` to `::1` first -- the two ends
/// of one command line must agree without asking DNS.
pub fn server_address(ip: Option<&str>, port: &str) -> anyhow::Result<SocketAddr> {
    let ip = ip.unwrap_or("127.0.0.1");
    let host = format!("{ip}:{port}");
    let resolved: Vec<SocketAddr> = host
        .to_socket_addrs()
        .with_context(|| format!("resolving {host:?}"))?
        .collect();
    resolved
        .iter()
        .copied()
        .find(SocketAddr::is_ipv4)
        .or_else(|| resolved.first().copied())
        .ok_or_else(|| anyhow!("{host:?} is not an address"))
}

/// Headless: one command in, its JSON events out, then exit.
///
/// See `docs/notes/client-lib.md`.
pub async fn run(args: &Args, command: &[String]) -> anyhow::Result<()> {
    let (mut client, mut link) = connect(args).await?;
    let result = run_once(&mut client, &mut link, command).await;
    // A best-effort goodbye lets the server tear the connection down now
    // instead of waiting out the idle timeout.
    link.goodbye().await;
    result
}

async fn run_once(client: &mut Client, link: &mut Link, command: &[String]) -> anyhow::Result<()> {
    let mut printer = NullSink::default();
    let msg = match client.command(command.to_vec(), &mut printer) {
        // Nothing to send, but a refusal it reported must still fail.
        Submission::Local => {
            return match printer.take_error() {
                Some(why) => Err(anyhow!(why)),
                None => Ok(()),
            };
        }
        // Rejected before the server saw it, so there is no event; the reason
        // still has to come out.
        Submission::Rejected => {
            let why = printer
                .take_error()
                .unwrap_or_else(|| "not a command".to_string());
            anyhow::bail!("{why}");
        }
        // Cannot happen here, but a silent `todo!()` would be worse than
        // saying so.
        Submission::Offline => anyhow::bail!("not connected to the server"),
        // Nothing to send: what it waits for is already arriving on this link.
        Submission::Send(msg) => msg,
    };
    let id = match &msg {
        ClientMessage::Command { id, .. } => *id,
        other => anyhow::bail!("{command:?} produced {other:?}, expected a command"),
    };
    // Another session's stream is not this process's output; the kind says
    // which one is. See `docs/notes/client-lib.md`.
    let watched = match &msg {
        ClientMessage::Command { name, args, .. } => {
            client.session_named(name, args).map(str::to_string)
        }
        _ => None,
    };
    // Bodies flow only for watched sessions: the one read, or all listed when none named.
    let watch = match &watched {
        Some(name) => vec![name.clone()],
        None => client
            .sessions()
            .iter()
            .map(|session| session.name.clone())
            .collect(),
    };
    link.send(ClientMessage::Watch { sessions: watch })
        .await
        .map_err(|e| anyhow!("send failed: {e}"))?;
    link.send(msg)
        .await
        .map_err(|e| anyhow!("send failed: {e}"))?;

    // No deadline: what is awaited is the command's acknowledgement, not the
    // work it may start.
    loop {
        let Some(bytes) = link.recv().await else {
            anyhow::bail!("server disconnected");
        };
        let event = match decode_server(&bytes)? {
            ServerMessage::Event { event, .. } => event,
            // The greeting and the refusal are the handshake's, not this answer's.
            ServerMessage::Hello { .. } | ServerMessage::Denied { .. } => continue,
        };
        // Feed the client too: a one-shot `set_session` still leaves a sticky
        // `session` behind.
        client.handle_event(event.clone(), &mut printer);
        // The event *is* the output; JSON lines survive `jq` and a pipe.
        if prints(watched.as_deref(), &event) {
            println!("{}", serde_json::to_string(&event)?);
        }
        if let Event::CmdResult {
            id: rid,
            ok,
            result,
        } = &event
        {
            if *rid == id {
                return if *ok {
                    Ok(())
                } else {
                    anyhow::bail!("{}", answer_text(result))
                };
            }
        }
    }
}

/// Whether a one-shot command prints this event.
///
/// # Invariant
///
/// A command that named a session prints that session's events and the ones that
/// name no session; another session's stream is not its answer, and its count
/// would disagree with what was printed. A command that named no session prints
/// everything. See `docs/notes/cli-bin-gongga.md`.
fn prints(watched: Option<&str>, event: &Event) -> bool {
    watched.is_none_or(|name| event.session().is_none_or(|s| s == name))
}

/// Headless: the commands the server publishes, then exit.
///
/// # Invariant
///
/// The list is the greeting's, never a copy kept here: a script can register a
/// command, and a front-end that named the built-in six would hide the seventh.
pub async fn list_commands(args: &Args) -> anyhow::Result<()> {
    let (client, link) = connect(args).await?;
    let commands = client.commands();
    link.goodbye().await;
    println!(
        "{} command(s); run one with `gongga <command> <args>`; each takes line says its shape.",
        commands.len()
    );
    for command in commands {
        // Who runs it is the reader's business: a client command is the
        // operator's own, and a script's is not built in.
        let target = match command.target {
            protocol::CommandTarget::Server => String::new(),
            protocol::CommandTarget::ServerScript => " [script]".to_string(),
            protocol::CommandTarget::Client => " [client-side]".to_string(),
        };
        println!(
            "{}{} -- {}\n    takes: {}",
            command.name,
            target,
            command.description,
            commands::signature(Some(&command)),
        );
    }
    Ok(())
}

// Connection

/// A resolved address and key, fixed for the life of the process.
///
/// # Invariant
///
/// What to dial, and nothing about who may stop the server: a client reads a
/// server, and only the process that started one decides its lifetime. See
/// `docs/notes/client-lib.md`.
#[derive(Clone)]
pub struct Endpoint {
    addr: SocketAddr,
    key: String,
}

/// The address this client would dial, without needing its key.
pub fn server_of(conn: &Connection) -> anyhow::Result<SocketAddr> {
    resolve_server(conn)
}

pub fn endpoint(args: &Connection) -> anyhow::Result<Endpoint> {
    let addr = resolve_server(args)?;
    let key = resolve_key(args)
        .ok_or_else(|| anyhow!("no connection key: pass --key or set GONGGA_KEY"))?;
    Ok(Endpoint { addr, key })
}

/// Why a dial did not produce a link.
pub enum DialFailure {
    /// Asking again cannot help: wrong key, malformed address.
    Fatal(anyhow::Error),
    /// The address refused the datagram: nothing is listening there -- the one
    /// failure a server start answers.
    NoListener(anyhow::Error),
    /// Worth retrying: the server is not listening right now.
    Temporary(anyhow::Error),
    /// The server answered with another wire protocol than this client speaks.
    ///
    /// # Invariant
    ///
    /// A handoff successor expects this while the old server still answers;
    /// `Hello.protocol` is read raw before any greeting decode.
    ProtocolMismatch { server: u32, client: u32 },
}

impl DialFailure {
    pub fn message(&self) -> String {
        match self {
            DialFailure::Fatal(e) | DialFailure::NoListener(e) | DialFailure::Temporary(e) => {
                e.to_string()
            }
            DialFailure::ProtocolMismatch { server, client } => format!(
                "wire protocol mismatch: server speaks {server}, this client speaks {client}; \
                 stage and swap with client/ui parts so this client is replaced too"
            ),
        }
    }

    pub fn is_fatal(&self) -> bool {
        matches!(self, DialFailure::Fatal(_))
    }

    /// Whether starting a server where this dial went is what would fix it.
    pub fn nothing_listening(&self) -> bool {
        matches!(self, DialFailure::NoListener(_))
    }

    pub fn into_error(self) -> anyhow::Error {
        match self {
            DialFailure::Fatal(e) | DialFailure::NoListener(e) | DialFailure::Temporary(e) => e,
            DialFailure::ProtocolMismatch { .. } => anyhow!("{}", self.message()),
        }
    }
}

/// Dials, authenticates, and waits for the greeting; binds a fresh local port.
///
/// See `docs/notes/client-lib.md`.
pub async fn dial(endpoint: Endpoint) -> Result<(Link, Greeting), DialFailure> {
    let socket = Arc::new(
        UdpSocket::bind("0.0.0.0:0")
            .await
            .map_err(|e| DialFailure::Temporary(e.into()))?,
    );
    let config = ChannelConfig::default().tune_for_peer(endpoint.addr);
    let channel = protocol::connect(socket, endpoint.addr, config)
        .await
        .map_err(|e| DialFailure::Temporary(anyhow!("{e}")))?;
    let (wire, mut stream) = channel.split();

    let hello = encode_client(&ClientMessage::Hello {
        client: client_info(),
        key: endpoint.key.clone(),
    })
    .map_err(|e| DialFailure::Fatal(e.into()))?;
    if let Err(e) = wire.send(hello).await {
        // The socket, not the sink, tells a refusal from a hang-up.
        // See `docs/notes/client-lib.md`.
        return Err(if stream.refused() {
            no_listener(endpoint.addr)
        } else {
            DialFailure::Temporary(anyhow!("handshake failed: {e}"))
        });
    }

    // The greeting confirms the handshake and downloads the catalog.
    let greeting = tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.recv())
        .await
        .map_err(|_| {
            DialFailure::Temporary(anyhow!(
                "no response from {} within {HANDSHAKE_TIMEOUT:?}",
                endpoint.addr
            ))
        })?;
    let Some(greeting) = greeting else {
        // A channel that ends before a greeting ended on one of two facts, and
        // the socket is the one that knows which.
        return Err(if stream.refused() {
            no_listener(endpoint.addr)
        } else {
            DialFailure::Temporary(anyhow!(
                "{} closed the connection during the handshake",
                endpoint.addr
            ))
        });
    };

    // Invariant: check `Hello.protocol` before full decode so a new field cannot hide a mismatch.
    if let Some(other) = greeting_protocol(&greeting)
        && other != protocol::PROTOCOL_VERSION
    {
        return Err(DialFailure::ProtocolMismatch {
            server: other,
            client: protocol::PROTOCOL_VERSION,
        });
    }
    let msg = decode_server(&greeting)
        .map_err(|e| DialFailure::Temporary(anyhow!("decoding server greeting: {e}")))?;
    if let ServerMessage::Denied { reason } = &msg {
        return Err(DialFailure::Fatal(anyhow!(
            "server refused the connection: {reason}"
        )));
    }
    Ok((Link { sink: wire, stream }, Greeting(msg)))
}

/// The protocol number a greeting states, read without decoding `ServerInfo`.
fn greeting_protocol(bytes: &[u8]) -> Option<u32> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value.get("t")?.as_str()? != "hello" {
        return None;
    }
    u32::try_from(value.get("v")?.get("protocol")?.as_u64()?).ok()
}

/// The one spelling of a refusal: a front-end reads `NoListener` as "start a
/// server", never as a retry.
fn no_listener(addr: SocketAddr) -> DialFailure {
    DialFailure::NoListener(anyhow!("nothing is listening at {addr}"))
}

/// The server's greeting, already decoded and opaque to a front-end.
pub struct Greeting(ServerMessage);

impl Greeting {
    /// The pid of the server that sent this: who is answering the dial.
    pub fn pid(&self) -> u32 {
        match &self.0 {
            ServerMessage::Hello { server, .. } => server.pid,
            _ => 0,
        }
    }

    /// The watchdog the answering server runs under, when one started it.
    ///
    /// # Invariant
    ///
    /// A front-end that spawned a server holds the watchdog's pid, so "is this
    /// mine" is answered by either pid -- and a stop that kills only the one
    /// answering is undone by the watchdog.
    pub fn supervisor(&self) -> Option<u32> {
        match &self.0 {
            ServerMessage::Hello { server, .. } => server.supervisor,
            _ => None,
        }
    }

    /// The pid whose lifetime that server shares: closing it stops the server.
    pub fn owner(&self) -> Option<u32> {
        match &self.0 {
            ServerMessage::Hello { server, .. } => server.owner,
            _ => None,
        }
    }

    /// Brings a client up to date: catalog, session list, model; this is the
    /// resync.
    pub fn apply(self, client: &mut Client, sink: &mut dyn Sink) {
        client.handle(self.0, sink);
    }
}

/// A client for this process's home, built without touching the network.
///
/// # Invariant
///
/// No state is read: `client.toml` is the window's, and a one-shot command names
/// every argument it means. The home is here for one reason -- where `skills/`
/// is read from -- and never for anything this process would write.
pub fn build_client(args: &Args) -> Client {
    let home = home_dir(args.conn.home.as_deref());
    Client::new(Catalog::new(), home)
}

/// Connects and returns a client that already knows the server's catalog.
/// One-shot only: it never reconnects.
async fn connect(args: &Args) -> anyhow::Result<(Client, Link)> {
    // One-shot mode's caller is a script: add the usual cause to the words.
    let (link, greeting) = match dial(endpoint(&args.conn)?).await {
        Ok(pair) => pair,
        Err(failure) if failure.is_fatal() => return Err(failure.into_error()),
        Err(failure) => {
            return Err(anyhow!(
                "{}; is a server running? Start one with `{} serve <port>`",
                failure.message(),
                typed_name()
            ));
        }
    };
    let mut client = build_client(args);
    greeting.apply(&mut client, &mut NullSink::default());
    Ok((client, link))
}

/// Identifies this client to the server.
///
/// # Invariant
///
/// No lifetime of anybody's: a hello says who is reading the server, and never
/// who may stop it. See `docs/notes/client-lib.md`.
fn client_info() -> ClientInfo {
    ClientInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        label: client_label(),
        // Only this process knows whose shell it is: `subscribe` needs it.
        session: calling_session(),
        // And only the operating system knows what started it: a `cancel` needs it.
        parent: parent_of_this_process(),
    }
}

/// The program that started this one, as `name/pid`.
///
/// # Invariant
///
/// Read from the process table, not from the environment. `GONGGA_SESSION` names the
/// session a shell belongs to and says nothing about which program ran what; a row
/// that only carries the client's own pid cannot be placed, and that is exactly the
/// question a `cancel` raises. See `docs/notes/protocol-message.md`.
fn parent_of_this_process() -> Option<String> {
    let (pid, name) = platform_parent()?;
    Some(match name {
        Some(name) => format!("{name}/pid-{pid}"),
        None => format!("pid-{pid}"),
    })
}

#[cfg(windows)]
fn platform_parent() -> Option<(u32, Option<String>)> {
    use std::os::raw::c_void;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;

    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentProcessId() -> u32;
    }

    let mut entry = ProcessEntry32W {
        dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
        cnt_usage: 0,
        th32_process_id: 0,
        th32_default_heap_id: 0,
        th32_module_id: 0,
        cnt_threads: 0,
        th32_parent_process_id: 0,
        pc_pri_class_base: 0,
        dw_flags: 0,
        sz_exe_file: [0; 260],
    };
    // SAFETY: the handle is closed below, and `entry` is a live, correctly sized
    // PROCESSENTRY32W for both calls.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == -1 {
            return None;
        }
        let me = GetCurrentProcessId();
        let mut answer = None;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32_process_id == me {
                    let parent = entry.th32_parent_process_id;
                    let name = String::from_utf16_lossy(&entry.sz_exe_file)
                        .trim_end_matches('\0')
                        .to_string();
                    answer = Some((parent, (!name.is_empty()).then_some(name)));
                    break;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        answer
    }
}

#[cfg(unix)]
fn platform_parent() -> Option<(u32, Option<String>)> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // `pid (comm) state ppid ...`: the comm may hold spaces, so count from the close.
    let after = stat.rsplit_once(')')?.1;
    let ppid: u32 = after.split_whitespace().nth(1)?.parse().ok()?;
    let name = std::fs::read_to_string(format!("/proc/{ppid}/comm"))
        .ok()
        .map(|comm| comm.trim().to_string())
        .filter(|comm| !comm.is_empty());
    Some((ppid, name))
}

#[cfg(not(any(windows, unix)))]
fn platform_parent() -> Option<(u32, Option<String>)> {
    None
}

/// What this program calls itself on the wire: its own file name and its pid.
///
/// # Invariant
///
/// The program's name, not the crate's: a window, a one-shot command and the
/// bundle's own `gongga` all dial through this one function, and a record of who
/// asked is only readable if it says which of them it was. See
/// `docs/notes/client-lib.md`.
fn client_label() -> String {
    let program = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "cli".to_string());
    format!("{program}/pid-{}", std::process::id())
}

/// The session whose shell started this process, if any.
///
/// # Invariant
///
/// The environment only, never a sticky argument: `--session` names who a command
/// acts on, and this is who ran it.
fn calling_session() -> Option<String> {
    std::env::var("GONGGA_SESSION")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn home_dir(explicit: Option<&Path>) -> PathBuf {
    explicit
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("GONGGA_HOME").map(PathBuf::from))
        .or_else(|| dirs::home_dir().map(|h| h.join(".gongga")))
        .unwrap_or_else(|| PathBuf::from(".gongga"))
}

/// The process environment, injected so precedence can be tested.
type Env = dyn Fn(&str) -> Option<String>;

fn process_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// `--server`, then `GONGGA_SERVER`, then `[server] bind` in config.toml.
fn resolve_server(args: &Connection) -> anyhow::Result<SocketAddr> {
    resolve_server_with(args, &process_env)
}

fn resolve_server_with(args: &Connection, env: &Env) -> anyhow::Result<SocketAddr> {
    if let Some(s) = &args.server {
        return s.parse().with_context(|| format!("parsing --server {s:?}"));
    }
    if let Some(s) = env("GONGGA_SERVER") {
        return s
            .parse()
            .with_context(|| format!("parsing GONGGA_SERVER {s:?}"));
    }
    if let Some(bind) = config_value(args, |c| c.server.as_ref().and_then(|s| s.bind.clone())) {
        return bind
            .parse()
            .with_context(|| format!("parsing bind {bind:?}"));
    }
    Ok(DEFAULT_SERVER.parse().unwrap())
}

/// The variable a server reads a key from, and a client looks one up in.
pub const KEY_ENV: &str = "GONGGA_KEY";

/// `--key`, then `GONGGA_KEY`, then what the home itself carries.
pub(crate) fn resolve_key(args: &Connection) -> Option<String> {
    resolve_key_with(args, &process_env)
}

fn resolve_key_with(args: &Connection, env: &Env) -> Option<String> {
    if let Some(k) = &args.key {
        return Some(k.clone());
    }
    env(KEY_ENV).or_else(|| key_from_home(&home_dir(args.home.as_deref())))
}

/// Whether two spellings name one directory: one may be relative.
fn same_home(server: &str, mine: &Path) -> bool {
    let theirs = Path::new(server);
    let theirs = theirs
        .canonicalize()
        .unwrap_or_else(|_| theirs.to_path_buf());
    let mine = mine.canonicalize().unwrap_or_else(|_| mine.to_path_buf());
    theirs == mine
}

/// The key this process would present to the server of `home`.
pub(crate) fn key_of(home: &Path) -> Option<String> {
    process_env("GONGGA_KEY").or_else(|| key_from_home(home))
}

/// What a home says its key is: `server.key`.
///
/// # Invariant
///
/// One reader for both questions -- "what do I present" and "is anything
/// there" -- so the two can never disagree about which key a home means.
pub(crate) fn key_from_home(home: &Path) -> Option<String> {
    std::fs::read_to_string(home.join("server.key"))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[derive(serde::Deserialize)]
struct FileConfig {
    server: Option<FileServer>,
}

#[derive(serde::Deserialize)]
struct FileServer {
    bind: Option<String>,
}

fn config_value(args: &Connection, pick: impl Fn(&FileConfig) -> Option<String>) -> Option<String> {
    config_in(&home_dir(args.home.as_deref()), pick)
}

fn config_in(home: &Path, pick: impl Fn(&FileConfig) -> Option<String>) -> Option<String> {
    let text = std::fs::read_to_string(home.join("config.toml")).ok()?;
    let cfg: FileConfig = toml::from_str(&text).ok()?;
    pick(&cfg)
}

/// An answer as text: a string as it is, a document as its JSON.
fn answer_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The rows a command's result carries, when its result is a row list.
fn rows_of(result: &serde_json::Value) -> Option<Vec<(Option<u64>, Event)>> {
    let items = result.as_array()?;
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let object = item.as_object()?;
        if object.len() != 2 || !object.contains_key("index") || !object.contains_key("event") {
            return None;
        }
        let index = match &object["index"] {
            serde_json::Value::Null => None,
            other => Some(other.as_u64()?),
        };
        let event = serde_json::from_value(object["event"].clone()).ok()?;
        rows.push((index, event));
    }
    Some(rows)
}
