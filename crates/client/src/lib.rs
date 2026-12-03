//! `gongga-client`: the client library and command surface.
//!
//! See `docs/notes/client-lib.md`.

pub mod catalog;
pub mod child;
pub mod commands;
pub mod complete;
pub mod document;
pub mod json_command;
pub mod json_place;
pub mod json_text;
pub mod leaf;
pub mod notice;
pub mod render_wire;
pub mod runtime;
pub mod server;
pub mod store;
pub mod window_command;
pub mod window_index;
pub mod window_input;
pub mod window_journal;
pub mod window_refill;
pub mod window_roster;
pub mod window_select;
pub mod window_state;
pub mod window_sync;

pub use crate::catalog::Catalog;
pub use crate::complete::{Completer, Completion, Item, Offered, SharedCompleter, token_bounds};
pub use crate::server::{ensure, spawn, starts_here, stop};
pub use protocol;

use crate::store::Store;

use std::collections::{HashMap, HashSet};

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
    /// Connection key. Defaults to `[server] key` in ~/.gongga/config.toml.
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
    /// Do not draw the startup cover: a window driven by a script has no hands to
    /// dismiss it, and a keystroke it invents is input nobody typed.
    ///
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
/// See `docs/notes/tui-cache.md`.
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

/// Which line kind a server-named [`protocol::HeadKind`] is drawn as.
///
/// # Invariant
///
/// The mapping is a *style* decision, so it lives here and not on the wire: the
/// server says a call failed, and this crate decides that reads as a tool error
/// rather than as an error of the harness. A new kind is one arm here and one
/// look in the renderer, with no protocol change.
fn kind_of(kind: protocol::HeadKind) -> LineKind {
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

impl LineKind {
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
            // SPEC names no item for these: the harness's remarks and the answer
            // carry no mark -- an answer is prose, and a mark in front of it would
            // be a symbol SPEC does not name.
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
/// record rather than guessing a colour. See `docs/notes/tui-cache.md`.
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
    /// The status word, spelled: `idle`, `running`, `error`. A front-end that
    /// knows no protocol type can still draw it.
    pub status: String,
    /// SPEC's `full` pane title: the measurements, then what the session runs on.
    pub title: String,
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
    /// Replaces the whole text of a block: a call's structure, once known.
    fn rewrite(&mut self, _window: &str, _key: &str, _text: &str) {}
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
            self.relabel(window, key, &head_label(head), kind_of(head.kind));
        } else {
            self.stream(
                window,
                key,
                kind_of(head.kind),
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
    /// Drops what a window holds, keeping it: SPEC's command row shows the last
    /// `cmd` or `cmd_result`, not their history.
    fn clear(&mut self, _window: &str) {}
    /// The session the sticky `session` names: what the keys scroll and what a
    /// click sets. See `docs/notes/client-lib.md`.
    fn sticky_session(&mut self, _name: Option<&str>) {}
    /// A command's terminal outcome, by id.
    ///
    /// # Invariant
    ///
    /// Told for every answer, mine or not: a front-end that only watches its own
    /// still has to know which of its lines the server took. What it does with
    /// the news is its own -- SPEC's sticky follows an accepted `set_session`,
    /// and that entry is the front-end's to keep.
    fn settled(&mut self, _id: u64, _ok: bool) {}

    /// Every row of `session` up to `seq` has been handed over.
    ///
    /// # Invariant
    ///
    /// Told after the events that drew the row, so a front-end stamping its journal
    /// here states a fact about its own window -- which is what
    /// `SessionInfo::transcript` is later compared against.
    fn transcript(&mut self, _session: &str, _created: i64, _seq: i64) {}
    /// The stored row `seq` of `session` is being drawn by the calls that follow.
    ///
    /// # Invariant
    ///
    /// A row and its number together: what a window drew is written down with the
    /// transcript's own number, so the same rows can be handed over again from disk
    /// rather than asked for again. Only the side that receives a `(seq, event)`
    /// pair can do this -- a front-end sees text and has no number to key it with.
    /// See `docs/notes/client-lib.md`.
    fn row(&mut self, _window: &str, _seq: u64, _event: &Event) {}

    /// `window` is about to be refilled: drop what no stored row accounts for.
    ///
    /// # Invariant
    ///
    /// Only the tail. Everything up to the window's stamp was drawn from rows that
    /// still exist; keeping the half-written block would show it twice.
    fn rewind(&mut self, _window: &str) {}

    /// The rows a window holds, as the copy decided them: `first..=last`.
    fn trim(&mut self, _window: &str, _first: i64, _last: i64) {}
    /// The rows handed over from here on are older than the ones `window` holds.
    ///
    /// # Invariant
    ///
    /// A page of the past is drawn where the transcript puts it -- above what the
    /// window already holds -- and nothing is dropped: the page is the rows the
    /// transcript has just before the window's oldest one.
    fn older(&mut self, _window: &str) {}
    /// A page of the past, whole: the rows go above what `window` holds.
    ///
    /// # Invariant
    ///
    /// One call for one page, and its rows are finished. A front-end that takes
    /// its rows one at a time appends them, and the past is then drawn where the
    /// present is -- which is why the page is an order rather than a stream of
    /// calls. The default replays it for a front-end that has no place for a page
    /// of its own, and appends too. See `docs/notes/client-render-wire.md`.
    fn older_page(&mut self, window: &str, rows: &[PastRow]) {
        for row in rows {
            match row {
                PastRow::Call { key, head, .. } => {
                    self.stream(
                        window,
                        key,
                        kind_of(head.kind),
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
    /// A page of newer rows landed, whole: the rows go below what `window` holds.
    ///
    /// # Invariant
    ///
    /// One call for one page, for the same reason [`Sink::older_page`] is: the rows
    /// are finished and their order is the transcript's, so a front-end that took
    /// them one at a time would draw the present before the past. The default
    /// replays them for a front-end that has no place for a page of its own.
    fn newer_page(&mut self, window: &str, rows: &[PastRow]) {
        for row in rows {
            match row {
                PastRow::Call { key, head, .. } => {
                    self.stream(
                        window,
                        key,
                        kind_of(head.kind),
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

    /// A page of older rows landed, so `window` holds every row from `floor` up.
    ///
    /// # Invariant
    ///
    /// Nothing is restamped: a page of the past does not move the row the window
    /// ends at, so `drawn` is the number it already had. `floor` is the oldest row
    /// the window holds, and the next page above is counted from it.
    fn landed(&mut self, _window: &str, _created: i64, _drawn: i64, _floor: i64) {}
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

/// One page of the past, collected before it is drawn.
///
/// # Invariant
///
/// A page is what has already happened, so its rows are finished when it is
/// handed over: a call and the label its result gave it are one row, and a block
/// is never left open. News that is not a row -- a note, the layout, the sticky
/// session -- is not the page's: this sink records rows and drops the rest.
/// See `docs/notes/client-lib.md`.
#[derive(Default)]
pub(crate) struct Page {
    pub(crate) rows: Vec<PastRow>,
    /// Where the block under a key is, while the page is still being collected.
    at: HashMap<String, usize>,
    /// The transcript row the sink is on: what each row it makes is stamped with.
    seq: i64,
}

impl Page {
    fn block(&mut self, key: &str) -> Option<&mut PastRow> {
        let at = self.at.get(key).copied()?;
        self.rows.get_mut(at)
    }
}

impl Sink for Page {
    /// A page is read back by number: every row keeps the one it came from.
    fn row(&mut self, _window: &str, seq: u64, _event: &Event) {
        self.seq = seq as i64;
    }

    fn line(&mut self, _window: &str, kind: LineKind, text: &str) {
        self.rows.push(PastRow::Line {
            seq: self.seq,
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
        // The newest row drawn into the block is where the block ends.
        let row_seq = self.seq;
        if let Some(PastRow::Block {
            tag: label,
            text: body,
            seq: at_seq,
            ..
        }) = self.block(key)
        {
            *at_seq = row_seq;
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
                seq: self.seq,
                from: self.seq,
                key: key.to_string(),
                kind,
                tag: tag.to_string(),
                text: text.to_string(),
                rows: Vec::new(),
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
            index: self.seq,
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
    /// The next block name this client will mint, per window.
    ///
    /// # Invariant
    ///
    /// A block's name is this client's, never the meaning that carried it. See
    /// [`Client::block_of`] and `docs/notes/client-lib.md`.
    blocks: HashMap<String, u64>,
    /// The block a part is still being written into, by window and part identity.
    ///
    /// # Invariant
    ///
    /// Only a part that has not ended is here: `done` closes a block and forgets
    /// it, so the next row opens a block of its own whatever it is called.
    nodes: HashMap<(String, String), String>,
    /// Which window each accepted command's result belongs to, from its echo.
    results: HashMap<u64, String>,
    /// Command lines sent and not answered yet, oldest first, by command id.
    ///
    /// # Invariant
    ///
    /// The words are the operator's until the server answers them: a line leaves
    /// this list on its `cmd_result`, and a link that ends first gives it back
    /// through `set_offline`. See `docs/notes/client-lib.md`.
    unconfirmed: Vec<(u64, String)>,
    sessions: Vec<SessionInfo>,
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
    /// Another build or home: part of the facts, which no note can wipe.
    build_note: Option<String>,
    home_note: Option<String>,
    /// SPEC's `active_quota` rows, newest request first, at most
    /// [`QUOTA_PROVIDERS`] of them.
    quota: Vec<QuotaRow>,
    /// The copy of the server's state, where the ledger is read and written.
    store: Option<Store>,
    /// Per session: what this link holds that is not the ledger. See [`InFlight`].
    in_flight: HashMap<String, InFlight>,
    /// The position of the last event applied on this link: a jump is a hole.
    cursor: Option<u64>,
}

/// One session's ledger, as the row the copy holds.
///
/// # Invariant
///
/// The numbers a reconciliation needs, and nothing else: the row the server has
/// written to, the row the window says it draws, the interval the copy holds, the
/// interval the window wants, and whether a refill was refused. The copy in
/// `crates/client/src/store.rs` is where they live -- [`Client::sync`] reads one row
/// and [`Client::write_sync`] writes it back -- so there is no second copy of them
/// in memory that could disagree with the file. See `docs/notes/client-store.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncRow {
    /// Its `created_at`: a name handed out again is a different transcript.
    created: i64,
    /// The last row the server says it has written.
    server: i64,
    /// The row the front-end says its own journal ends at, `None` until it declares
    /// one: nothing may be fetched on its behalf before then.
    drawn: Option<i64>,
    /// Every row of the transcript the copy holds, by number. See [`Actual`].
    ///
    /// # Invariant
    ///
    /// Written where a row is handed to the copy and nowhere else, so it answers
    /// "is this row already mine" exactly -- by number, never by range. A window
    /// whose rows are not one run is a window that read a range of its own, and a
    /// guess about the rows between would either draw one twice or lose it.
    actual: Actual,
    /// The interval the view wants to hold: `(first, last)`, `(0, 0)` for none.
    ///
    /// # Invariant
    ///
    /// The window's viewport plus a margin, moved only when the viewport comes within
    /// one step of its edge. It decides two things and nothing else: a row outside it
    /// is not handed over, and the rows inside it that the drawing lacks are asked
    /// for. See `crates/client/src/runtime.rs`.
    expected: (i64, i64),
    /// Set when a refill was refused, so a drawing window cannot spin.
    ///
    /// # Invariant
    ///
    /// Cleared by a greeting and nothing else: a refusal answers one range, not a moment.
    blocked: bool,
}

/// What a live link holds about one session: the half of the reconciliation that is
/// not the ledger.
///
/// # Invariant
///
/// Everything here dies with the connection, which is why none of it is a column: a
/// refill's answer arrives on the link that asked, the events it deferred were
/// numbered on that link's stream, and `loaded`/`snapshot_cursor` describe the one
/// picture that link was given. A greeting drops what a dead link left, and a restart
/// reads none of it.
#[derive(Debug, Default)]
struct InFlight {
    /// The refill in flight, when one is. See [`Fill`].
    fill: Option<Fill>,
    /// Live events held back until the fetched pages reach their snapshot's tail.
    ///
    /// # Invariant
    /// Live events wait until the fetched pages reach their snapshot's tail.
    deferred: Vec<(u64, Event)>,
    /// Whether a page has been read for this window on this link at all.
    ///
    /// # Invariant
    ///
    /// Not the same as "in sync": a window that was never given a page holds
    /// nothing, and the first thing it is owed is the *tail* -- the rows a pane can
    /// draw -- not the transcript. See `docs/notes` on lazy retrieval.
    loaded: bool,
    /// The stream position the page the window holds is a picture of.
    snapshot_cursor: Option<u64>,
}

/// What a fill is for: the window itself, or one page beside it.
///
/// # Invariant
///
/// `Whole` and `Tail` both fill the window -- the first after emptying it -- and a
/// page never rewinds and never restamps the end it is not anchored on. See
/// [`Client::ask_transcript`], [`Client::ask_older`], [`Client::ask_newer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FillKind {
    /// The window is emptied and the answer is all of it.
    Whole,
    /// The rows after the window's stamp: the window keeps what it had.
    Tail,
    /// The rows above what the window holds.
    Older,
    /// The rows below what the window holds.
    Newer,
}

impl Fill {
    /// Whether this fill reads a page beside the window rather than filling it.
    fn page(&self) -> bool {
        matches!(self.kind, FillKind::Older | FillKind::Newer)
    }
}

/// The range a copy holds: one interval, no hole.
///
/// # Invariant
///
/// Two numbers and nothing else. A row outside it is not held, so it is owed again
/// rather than believed present. A range that would leave a gap is not one this model
/// has: the rows between come back when the view reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Actual {
    first: i64,
    last: i64,
}

impl Actual {
    fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether nothing is held; `seq` counts from 1, so `first == 0` says so.
    fn is_empty(self) -> bool {
        self.first == 0
    }

    /// The interval, `(0, 0)` when nothing is held.
    fn bounds(self) -> (i64, i64) {
        (self.first, self.last)
    }

    fn contains(&self, seq: i64) -> bool {
        !self.is_empty() && self.first <= seq && seq <= self.last
    }

    /// Takes one row at an edge, and answers whether it belonged to this interval.
    fn insert(&mut self, seq: i64) -> bool {
        if self.is_empty() {
            self.first = seq;
            self.last = seq;
            return true;
        }
        if seq < self.first.saturating_sub(1) || seq > self.last.saturating_add(1) {
            return false;
        }
        self.first = self.first.min(seq);
        self.last = self.last.max(seq);
        true
    }

    fn insert_run(&mut self, lo: i64, hi: i64) {
        if lo > hi {
            return;
        }
        if self.is_empty() {
            self.first = lo;
            self.last = hi;
            return;
        }
        if lo <= self.last.saturating_add(1) && hi.saturating_add(1) >= self.first {
            self.first = self.first.min(lo);
            self.last = self.last.max(hi);
        }
    }

    fn cut_above(&mut self, seq: i64) {
        if self.is_empty() || seq >= self.last {
            return;
        }
        if seq < self.first {
            self.clear();
        } else {
            self.last = seq;
        }
    }

    fn retain(&mut self, first: i64, last: i64) {
        if self.is_empty() {
            return;
        }
        let lo = self.first.max(first);
        let hi = self.last.min(last);
        if hi < lo {
            self.clear();
        } else {
            self.first = lo;
            self.last = hi;
        }
    }

    fn floor(&self, top: i64) -> Option<i64> {
        self.contains(top).then_some(self.first)
    }

    fn held_floor(&self) -> Option<i64> {
        (!self.is_empty()).then_some(self.first)
    }
}

impl SyncRow {
    /// A name seen for the first time: nothing drawn, nothing held, nothing wanted.
    fn fresh(created: i64, server: i64) -> Self {
        Self {
            created,
            server,
            drawn: Some(0),
            actual: Actual::default(),
            expected: (0, 0),
            blocked: false,
        }
    }

    /// The row, read back. The column order is the table's, and this is the one place
    /// that knows it.
    fn from_values(v: [i64; 9]) -> Self {
        Self {
            created: v[0],
            server: v[1],
            drawn: (v[3] != 0).then_some(v[2]),
            actual: Actual {
                first: v[4],
                last: v[5],
            },
            expected: (v[6], v[7]),
            blocked: v[8] != 0,
        }
    }

    /// The row, as the copy stores it.
    fn into_values(self) -> [i64; 9] {
        let (drawn, known) = match self.drawn {
            Some(seq) => (seq, 1),
            None => (0, 0),
        };
        let (lo, hi) = self.actual.bounds();
        [
            self.created,
            self.server,
            drawn,
            known,
            lo,
            hi,
            self.expected.0,
            self.expected.1,
            i64::from(self.blocked),
        ]
    }

    /// Whether rows below the copy are owed: the copy holds a middle of the
    /// session's `[1, server]`, and the server has rows under it.
    ///
    /// # Invariant
    ///
    /// The interval comparison the design states -- the server's state against the
    /// copy of it -- and the one `behind_one` could not express: that answers the
    /// row above, this answers whether there is anything below.
    pub fn owes_below(&self) -> bool {
        let (lo, _) = self.actual.bounds();
        lo > 1 && self.server > 0
    }

    /// The oldest row the copy holds, when it holds any.
    fn held_floor(&self) -> Option<i64> {
        self.actual.held_floor()
    }

    /// The oldest row of the run this window ends at, when it has one.
    fn floor(&self) -> Option<i64> {
        self.actual.floor(self.drawn?)
    }

    /// Whether the copy holds the row `seq` names: a repeat is not drawn again.
    ///
    /// # Invariant
    ///
    /// Exact, by number: `get_trajectory` asks for rows that exist and a replay asks
    /// for the same ones, so only the rows already handed over may be dropped.
    fn holds(&self, seq: u64) -> bool {
        self.actual.contains(seq as i64)
    }
}

/// A refill in flight: what the window is owed, and what arrived meanwhile.
///
/// # Invariant
///
/// The reply is a snapshot as of `as_of`, so a buffered event is either inside it
/// (`seq <= as_of`, dropped) or news (`seq > as_of`, applied after). That is the join:
/// no gap for want of a resend, no line twice for want of a number.
#[derive(Debug)]
struct Fill {
    /// The command's id, so its answer closes this fill.
    id: u64,
    /// What the bus sent while the answer was on its way.
    buffered: Vec<(u64, Event)>,
    rows: std::collections::BTreeMap<u64, Event>,
    open: Vec<Event>,
    /// What the answer is for: the window itself, or a page beside it.
    kind: FillKind,
}

/// What the operator typed, for the purpose of echoing it back into the log.
#[derive(Clone, Copy)]
enum Echo<'a> {
    /// A `/command`, echoed as typed.
    Command,
    /// Prose, echoed as prose -- and coloured as the user's turn, so a reply
    /// has the question above it.
    Message(&'a str),
}

impl Client {
    /// Echoes what the operator typed into the window its command named.
    /// Echoes the line where its answer will be read.
    ///
    /// # Invariant
    ///
    /// A command that acts on this window answers on the command line, so its echo
    /// goes there too: an answer without its question reads as a line of somebody
    /// else's transcript that landed in the wrong place.
    fn show(&self, sink: &mut dyn Sink, echo: &Echo<'_>, text: &str, session: Option<&str>) {
        let window = self.command_line(session);
        match echo {
            Echo::Command => sink.line(&window, LineKind::Command, text),
            Echo::Message(prose) => sink.line(&window, LineKind::User, prose),
        }
    }

    /// Writes the command row, replacing what it held.
    ///
    /// # Invariant
    ///
    /// SPEC's row is `last cmd | cmd_result`: it shows the last thing the operator
    /// asked or was told, not a log. So every client-side answer replaces the one
    /// before it -- a `set_render` twice is one row, not two. A line that belongs
    /// to a session is written to that session's window and keeps its history.
    fn row(&self, sink: &mut dyn Sink, kind: LineKind, text: &str) {
        let window = self.command_window();
        sink.clear(&window);
        sink.line(&window, kind, text);
    }

    /// The command row, for a front-end that answered a line itself.
    ///
    /// # Invariant
    ///
    /// The window naming is this layer's, because only it knows which sessions
    /// exist: an answer goes where a command's answer goes, whatever ran it.
    pub fn say(&self, kind: LineKind, text: &str, sink: &mut dyn Sink) {
        self.row(sink, kind, text);
    }

    /// The echo of a command line, for a front-end that answered it itself.
    ///
    /// # Invariant
    ///
    /// The same window `run_client_command` would have used: a command that names
    /// a session is echoed where that session's lines are read.
    pub fn echo(&self, tokens: &[String], session: Option<&str>, sink: &mut dyn Sink) {
        self.show(
            sink,
            &Echo::Command,
            &format!("/{}", tokens.join(" ")),
            session,
        );
    }

    /// Echoes a command line already spelled out -- the JSON form -- as typed,
    /// where its answer is read.
    pub fn echo_command(&self, text: &str, session: Option<&str>, sink: &mut dyn Sink) {
        self.show(sink, &Echo::Command, text, session);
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
                    SessionStatus::Error => "error",
                }
                .to_string(),
                title: title_note(s),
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
    /// What a frame draws is what the front-end holds: a window that left the
    /// frame keeps its tree, so its rows reach it by being appended and are
    /// never asked for again. A window starts over only when its transcript
    /// moved, which is [`Self::declare_empty`]. See docs/notes/client-lib.md.
    pub fn set_shown(&mut self, names: Vec<String>) {
        self.shown = names;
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
    /// Two facts and no third: the sticky argument names, and the session a bare
    /// message goes to. This layer stores neither; it answers from them.
    pub fn set_sticky_vocabulary(&self, names: &[String], message_session: Option<&str>) {
        self.catalog.set_sticky_names(names);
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

    /// Where a command's echo and its result are read: a command that named a
    /// session belongs with that session's own lines.
    fn command_line(&self, session: Option<&str>) -> String {
        match session {
            Some(name) => name.to_string(),
            None => self.command_window(),
        }
    }

    /// Where an answer may still be read: its own window while the client draws it,
    /// and the command line otherwise.
    ///
    /// # Invariant
    ///
    /// A command that deletes its session is answered after the session left the
    /// list, so writing there would leave a line under a name the server hands out
    /// again -- and nobody would see it, because no pane draws that name any more.
    /// See `docs/notes/client-lib.md`.
    fn answer_window(&self, window: String) -> String {
        let live = window == self.command_window() || self.taken(&window);
        if live { window } else { self.command_window() }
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
    /// See `docs/notes/tui-tree.md`.
    fn layout(&self) -> Layout {
        Layout {
            listed: self.listed(),
            shown: self.split(),
            command: self.command_window(),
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
    /// keeps the place it had, last. See `docs/notes/tui-tree.md`.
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
            results: HashMap::new(),
            unconfirmed: Vec::new(),
            calls: HashSet::new(),
            blocks: HashMap::new(),
            nodes: HashMap::new(),
            sessions: Vec::new(),
            seeded: Vec::new(),
            model: "-".to_string(),
            next_id: Self::seed_command_id(),
            quiet: HashMap::new(),
            quiet_skills: HashMap::new(),
            connected: false,
            attempts: 0,
            draining: false,
            server_changed: false,
            build_note: None,
            home_note: None,
            quota: Vec::new(),
            store: None,
            in_flight: HashMap::new(),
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
        self.store = Store::open(&crate::store::state_path(root, endpoint)).ok();
        self.in_flight.clear();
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

    fn handle(&mut self, msg: ServerMessage, sink: &mut dyn Sink) {
        match msg {
            ServerMessage::Hello {
                server,
                commands,
                sessions,
                models,
                cursor,
                ..
            } => {
                self.model = server.model.clone();
                // A redial is a resync, so a session deleted while this client was
                // away leaves the list here too.
                self.set_sessions(sessions, sink);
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
                // A greeting opens a stream: a fill left set would never settle.
                for state in self.in_flight.values_mut() {
                    state.fill = None;
                    state.snapshot_cursor = None;
                }
                // A refusal answers one range, not a moment: the ledger of every
                // session this greeting stated is askable again.
                let named: Vec<String> = self.session_names();
                for name in named {
                    if let Some(mut row) = self.sync(&name)
                        && row.blocked
                    {
                        row.blocked = false;
                        self.write_sync(&name, row);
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
                self.build_note = (!server.build.is_empty() && server.build != protocol::BUILD)
                    .then(|| format!("build {}", server.build));
                let mine = self.home.clone();
                self.home_note = (!server.home.is_empty()
                    && !same_home(&server.home, mine.as_path()))
                .then(|| format!("home {}", server.home));
                self.refresh(sink);
            }
            ServerMessage::Denied { reason } => {
                sink.note(LineKind::Error, &format!("connection refused: {reason}"));
            }
            ServerMessage::Event { seq, event } => self.handle_delta(seq, event, sink),
            ServerMessage::Row { id, seq, event } => self.handle_row(id, seq, event, sink),
            // A kind this build does not know: the tag is what a reader needs;
            // the payload is the sending side's business.
            ServerMessage::Unknown { event, seq, .. } => {
                if let Some(seq) = seq {
                    self.advance_cursor(seq);
                }
                let kind = event
                    .get("t")
                    .and_then(|t| t.as_str())
                    .unwrap_or("?")
                    .to_string();
                let session = event.get("session").and_then(|s| s.as_str());
                sink.note(
                    LineKind::System,
                    &format!(
                        "[{kind}] an event this build does not know (session: {})",
                        session.unwrap_or("-")
                    ),
                );
            }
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
    /// A number that is not the one after the last is a hole, and nothing here
    /// invents what it held: the whole stream is marked holed, because what was
    /// missed is not one session's rows -- a deletion is one name and it may be the
    /// name that was lost. [`Client::take_hole`] is how a front-end hears it.
    ///
    /// While a refill is in flight its events wait here. See [`Fill`].
    fn handle_delta(&mut self, seq: Option<u64>, mut event: Event, sink: &mut dyn Sink) {
        let Some(seq) = seq else {
            // A command's own answer: no position in the stream, but a refill's
            // events do arrive this way.
            self.handle_event(event, sink);
            return;
        };
        if !self.advance_cursor(seq) {
            return;
        }
        if let Some(session) = event.session()
            && self
                .in_flight
                .get(session)
                .is_some_and(|state| state.snapshot_cursor.is_some_and(|cursor| seq <= cursor))
        {
            if restated(&event) {
                return;
            }
            let server = self.sync(session).map_or(0, |held| held.server);
            if let Event::Session { session } = &mut event {
                session.transcript = session.transcript.max(server);
            }
        }
        if let Some(session) = event.session()
            && let Some(state) = self.in_flight.get_mut(session)
            && let Some(fill) = state.fill.as_mut()
            && !fill.page()
            && row_of(&event)
        {
            fill.buffered.push((seq, event));
            return;
        }
        // One writer for a row: recorded, then drawn, so a fill cannot repeat it.
        // The number a row is recorded under is the transcript's own, never the
        // stream's: `expected` and the refills speak rows, and a published event's
        // position is another counter entirely. See `handle_delta`.
        if let Some(row) = row_number(&event)
            && let Some(session) = event.session().map(str::to_owned)
            && !self.apply_row(sink, &session, row as u64, &event)
        {
            return;
        }
        self.handle_event(event, sink);
    }

    fn advance_cursor(&mut self, seq: u64) -> bool {
        if self.cursor.is_some_and(|last| seq <= last) {
            return false;
        }
        if self
            .cursor
            .is_some_and(|last| last.checked_add(1) != Some(seq))
        {
            self.holed = true;
        }
        self.cursor = Some(seq);
        !self.holed
    }

    fn handle_row(&mut self, id: u64, seq: Option<u64>, event: Event, sink: &mut dyn Sink) {
        let Some(session) = event.session().map(str::to_owned) else {
            self.handle_event(event, sink);
            return;
        };
        let Some(state) = self.in_flight.get_mut(&session) else {
            return;
        };
        if let Some(fill) = state.fill.as_mut().filter(|fill| fill.id == id) {
            match seq {
                Some(seq) => {
                    fill.rows.insert(seq, event);
                }
                None => fill.open.push(event),
            }
            return;
        }
        if !self.results.contains_key(&id) {
            return;
        }
        let Some(seq) = seq else {
            self.handle_event(event, sink);
            return;
        };
        if self.sync(&session).is_some_and(|held| held.holds(seq)) {
            return;
        }
        self.apply_row(sink, &session, seq, &event);
        self.handle_event(event, sink);
    }

    /// One row handed to the copy, and to the window's record of what it holds.
    ///
    /// # Invariant
    ///
    /// The number and the row are one fact, written here and by nothing else. Every
    /// path a row takes -- live, buffered, replayed -- comes through here, or one drawn
    /// live is unknown to `Actual` and a later fill draws it again.
    ///
    /// Answers whether the row was the copy's: one outside the interval the view wants,
    /// or one that would open a hole, is not drawn and comes back later.
    fn apply_row(&mut self, sink: &mut dyn Sink, session: &str, seq: u64, event: &Event) -> bool {
        let seq = seq as i64;
        // A row is drawn, always: it is a row of the session's own table, and the
        // table has one order. What the window holds is `actual`, and only the window
        // states it -- a copy that added a row here would be describing a view it is
        // not looking at.
        // The row is also written where the rows live. The copy is the client's, so
        // the client writes it: a front-end has no store and no business having one.
        self.store_row(session, seq, event);
        sink.row(session, seq as u64, event);
        true
    }

    /// Writes one row of a transcript into the copy.
    ///
    /// # Invariant
    ///
    /// The row is the server's, under the key the server gave it: `(session_id, seq)`
    /// is an upsert, so a row delivered twice is stored once, and a row the copy has no
    /// session for is not stored at all -- the id is the server's to state.
    fn store_row(&self, session: &str, seq: i64, event: &Event) {
        let Some(store) = self.store.as_ref() else {
            return;
        };
        let Some((id, _)) = store.session_by_name(session) else {
            return;
        };
        let Ok(fields) = serde_json::to_value(event) else {
            return;
        };
        let display = fields.to_string();
        let kind = fields
            .get("t")
            .and_then(|t| t.as_str())
            .unwrap_or("row")
            .to_string();
        let call_id = fields.get("call_id").and_then(|c| c.as_str());
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let _ = store.upsert_row(
            id, seq, &kind, None, &display, call_id, None, None, created_at,
        );
    }

    /// One event from the server, given to the front-end whatever window it names.
    ///
    /// # Invariant
    ///
    /// Nothing here is dropped for belonging to a hidden session:
    /// `set_render_session` changes what a frame draws, never what the client is
    /// told. A front-end that records what it is handed -- the TUI's journal --
    /// therefore keeps a hidden session's rows, and showing it again draws them.
    /// See `docs/notes/client-lib.md`.
    pub(crate) fn handle_event(&mut self, event: Event, sink: &mut dyn Sink) {
        match event {
            Event::Cmd { id, name, args, .. } => {
                // Neither the completion's questions nor a refill is the operator's
                // line: the window does not print what healed it.
                if self.quiet.contains_key(&id) || self.is_fill(id) {
                    return;
                }
                // The session is the argument's kind, never its spelling: see
                // `docs/notes/client-lib.md`, `Client::command_line`.
                let session = self.session_named(&name, &args);
                let window = self.command_line(session);
                // The result carries only the id, so say now where its answer goes.
                self.results.insert(id, window.clone());
                // No `$`: SPEC's `cmd` item carries a symbol, and the mark
                // that says "this is a command" is the front-end's to draw.
                let line = format!(
                    "{name}{}",
                    render_args(&args, self.catalog.command(&name).as_ref())
                );
                // SPEC's row is `last cmd | cmd_result`: a command of no
                // session replaces the one before.
                if session.is_none() {
                    sink.clear(&window);
                }
                sink.line(&window, LineKind::Command, &line);
            }
            Event::CmdResult {
                id,
                message,
                ok,
                data,
                ..
            } => {
                self.unconfirmed.retain(|(other, _)| *other != id);
                // A refill's answer says how far its transcript reaches, nothing else.
                if self.settle_fill(id, ok, &message, data.as_ref(), sink) {
                    return;
                }
                // Before the row: an accepted command's news reaches the front-end.
                sink.settled(id, ok);
                if let Some(session) = self.quiet_skills.remove(&id) {
                    match (ok, data.as_ref()) {
                        (true, Some(answer)) => self.fill_skills(&session, answer),
                        // Asked again next time: a refusal is not an answer.
                        _ => self.catalog.fail_skills(&session),
                    }
                    return;
                }
                if let Some(remote) = self.quiet.remove(&id) {
                    match (ok, data.as_ref()) {
                        (true, Some(named)) => self.fill_listing(&remote, named),
                        // Asked again next time: a refusal is not an answer.
                        _ => self.catalog.fail_paths(&remote),
                    }
                    return;
                }
                // The rows a read answered with arrived as events before this;
                // what is left to say is the sentence about them.
                let window = self.results.remove(&id).unwrap_or_else(|| {
                    self.command_line(
                        data.as_ref()
                            .and_then(|d| d.get("session"))
                            .and_then(|s| s.as_str()),
                    )
                });
                // The session this answer was addressed to may be the one the
                // command just deleted, so its window is already gone.
                let window = self.answer_window(window);
                if !message.is_empty() {
                    let kind = if ok {
                        LineKind::Result
                    } else {
                        LineKind::Error
                    };
                    // The answer replaces the `cmd` line above it: one row is
                    // the last of the two, not both stacked.
                    if window == self.command_window() {
                        sink.clear(&window);
                    }
                    sink.line(&window, kind, &message);
                }
            }
            Event::Response(e) => self.handle_response(e, sink),
            Event::ToolCall(e) => self.handle_tool_call(e, sink),
            Event::ToolAnswer(e) => self.handle_tool_answer(e, sink),
            Event::Session { session } => {
                self.apply_session(session, sink);
                self.refresh(sink);
            }
            Event::SessionGone { name } => {
                self.drop_session(&name, sink);
                self.refresh(sink);
            }
            // Where a session's transcript ends: a stamp, never a line of its own.
            Event::Transcript {
                session,
                seq,
                first,
            } => {
                self.announce_transcript(&session, seq, first, sink);
            }
            // An edited roster: silent, and the catalog follows it.
            Event::Models { models } => self.catalog.set_models(models),
            Event::Commands { commands } => self.catalog.set_commands(commands),
            Event::Status {
                session,
                status,
                detail,
                outcome,
            } => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.name == session) {
                    s.status = status;
                }
                let label = match status {
                    SessionStatus::Idle => "idle",
                    SessionStatus::Running => "running",
                    SessionStatus::Error => "error",
                };
                let suffix = detail.map(|d| format!(" ({d})")).unwrap_or_default();
                let window = session.clone();
                let prefix = self.tag(&session, "");
                sink.line(
                    &window,
                    LineKind::System,
                    &format!("{prefix}{label}{suffix}"),
                );
                // Not a stop to announce: a cancelled turn, another client's session, a continued goal.
                let failed = status == SessionStatus::Error;
                let continues = !failed
                    && self.sessions.iter().any(|s| {
                        s.name == session && s.goal.as_deref() == Some(protocol::GOAL_RUNNING)
                    });
                if status != SessionStatus::Running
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
            // The row `cancel` writes first: the notice, and who asked.
            Event::Record { kind, .. } if kind == SERVER_STOP => {
                if !self.draining {
                    self.draining = true;
                    self.refresh(sink);
                }
            }
            // A log row is data, not conversation: the window draws what was said,
            // and `events` is how a reader asks for the rest.
            Event::Record { .. } => {}
            // A session's line is drawn in that session's window; a server-wide one stays.
            Event::Log {
                level,
                message,
                session,
            } => {
                let kind = match level {
                    LogLevel::Debug | LogLevel::Info => LineKind::System,
                    LogLevel::Warn | LogLevel::Error => LineKind::Error,
                };
                match session {
                    Some(session) => sink.line(&session, kind, &message),
                    None => sink.note(kind, &message),
                }
            }
        }
    }

    /// The block a part writes into, minting one when this is a new row.
    ///
    /// # Invariant
    ///
    /// A block's name is the client's, never the meaning that carried it: a transcript
    /// repeats its turns and steps under `REPLAY_TURN`, so a name built from
    /// `(turn, step, part)` names several rows at once. The number is monotonic per
    /// window, so a retired name is not handed out again.
    fn block_of(&mut self, window: &str, part: String, done: bool) -> String {
        let slot = (window.to_string(), part);
        if let Some(name) = self.nodes.get(&slot) {
            let name = name.clone();
            if done {
                self.nodes.remove(&slot);
            }
            return name;
        }
        let next = self.blocks.entry(window.to_string()).or_insert(0);
        let name = format!("{window}#{next}");
        *next += 1;
        if !done {
            self.nodes.insert(slot, name.clone());
        }
        name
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
        // A block belongs to the row its item is written as: the provider reuses
        // `item_id`, and a row number is handed out once.
        let key = match (&e.call_id, e.part) {
            (Some(call_id), ResponsePart::ToolCall) => format!("c:{call_id}"),
            // The row's own index, and nothing minted: a block and the page that
            // later rebuilds it must name the same row the same way, or one row is
            // two blocks. See `docs/notes/client-lib.md`.
            _ if e.index > 0 => format!("row:{}", e.index),
            _ if !e.item_id.is_empty() => format!("item:{}", e.item_id),
            _ => format!("{}:{}:{:?}", e.turn, e.step, e.part),
        };
        let (kind, label) = match e.part {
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
            // Handled above; the block path never sees one.
            ResponsePart::Input | ResponsePart::Inject => (LineKind::User, ""),
        };
        // The tag says which part of the answer this is; the window says who speaks.
        let prefix = self.tag(&e.session, label);
        let window = e.session.clone();
        let done = e.done && e.part != ResponsePart::ToolCall;
        sink.stream(&window, &key, kind, &prefix, &e.text, done);
    }

    /// A tool the model asked for: one block per call, so two calls in one turn
    /// stay two items.
    ///
    /// # Invariant
    ///
    /// The call id pairs this block with its result; their bodies stay separate.
    fn handle_tool_call(&mut self, e: protocol::ToolCallEvent, sink: &mut dyn Sink) {
        let key = format!("{CALL_KEY}{}", e.call_id);
        let streamed = !self.calls.insert(e.call_id.clone());
        sink.tool_call(&e.session, &key, &e.head, streamed, e.started_at);
    }

    /// A call's output, as one item: SPEC's `tool_result{ok, time (spent)}`.
    ///
    /// # Invariant
    ///
    /// Call and result are separate blocks, paired by call id. Only the final
    /// verdict supplies ✓/✕: an stderr chunk is output, not a failed call. The
    /// label is the verdict alone, because the call's summary is the row above
    /// and a result that repeated it would say the same tool twice.
    fn handle_tool_answer(&self, e: ToolAnswerEvent, sink: &mut dyn Sink) {
        let key = format!("{RESULT_KEY}{}", e.call_id);
        let (kind, done) = match &e.head {
            Some(head) => (kind_of(head.kind), true),
            // Output streams do not decide success or failure.
            None => (LineKind::ToolOutput, false),
        };
        let outcome = match &e.head {
            Some(head) => head_label(head),
            // Nothing is known yet, so the block opens bare and output is its own.
            None => String::new(),
        };
        // A verdict changes the existing result's label, never its identity.
        sink.stream(&e.session, &key, kind, &outcome, &e.text, done);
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
            self.forget_copy(&name);
            sink.forget(&name);
            self.forget_session(&name);
        }
        for old in &self.seeded {
            if !current.contains_key(old.name.as_str()) {
                self.forget_copy(&old.name);
                sink.forget(&old.name);
            }
        }
        // As published: a value completed for a session belongs to that
        // session's directory and machine.
        self.catalog.set_sessions(sessions.clone());
        for row in &sessions {
            self.stamp_server(row);
        }
        self.sessions = sessions;
        // The greeting is the validation: a name it leaves out is not drawn.
        self.seeded.clear();
    }

    /// Records what the server says about one session's transcript.
    ///
    /// # Invariant
    ///
    /// A session whose `created_at` moved is a different session under a reused
    /// name, and what the window drew belongs to the old one: the declaration is
    /// dropped. That `created_at` check is why the stamp is a pair and not a
    /// number -- `seq` alone compares two unrelated transcripts happily.
    fn stamp_server(&mut self, row: &SessionInfo) {
        // The copy holds the server's table: a session row is written where its rows
        // are, so a window's transcript is found by name in the database.
        if let Some(store) = self.store.as_ref() {
            let _ = store.upsert_session(row);
        }
        let Some(mut held) = self.sync(&row.name) else {
            self.write_sync(&row.name, SyncRow::fresh(row.created_at, row.transcript));
            return;
        };
        if held.created != row.created_at {
            // A different transcript under a reused name: what the window drew, and
            // what this link was told, belong to the old one.
            held.created = row.created_at;
            held.drawn = None;
            held.actual.clear();
            held.blocked = false;
            if let Some(state) = self.in_flight.get_mut(&row.name) {
                state.fill = None;
                state.deferred.clear();
                state.loaded = false;
            }
        }
        held.server = row.transcript;
        self.write_sync(&row.name, held);
    }

    /// Forgets a session's ledger, and the half of it this link held.
    ///
    /// # Invariant
    ///
    /// A name leaving the server is a deletion, and a name handed out again is a
    /// different transcript: the row goes rather than being stood on.
    fn forget_session(&mut self, name: &str) {
        self.in_flight.remove(name);
        if let Some(store) = self.store.as_ref()
            && let Err(e) = store.forget_sync(name)
        {
            eprintln!("client could not forget a sync row for {name}: {e}");
        }
    }

    /// One session row arrived: created, or changed.
    fn apply_session(&mut self, row: SessionInfo, sink: &mut dyn Sink) {
        let added = !self.sessions.iter().any(|s| s.name == row.name);
        // The server has just spoken about this name: the window's own row is the
        // older word and stops standing in for it.
        self.seeded.retain(|held| held.name != row.name);
        if self
            .sync(&row.name)
            .is_some_and(|held| held.created != row.created_at || row.transcript < held.server)
        {
            self.forget_copy(&row.name);
            sink.forget(&row.name);
            self.forget_session(&row.name);
        }
        self.stamp_server(&row);
        // A name never listed here has no journal either: the whole transcript is owed.
        if added && let Some(mut held) = self.sync(&row.name) {
            held.drawn = Some(0);
            self.write_sync(&row.name, held);
        }
        match self.sessions.iter_mut().find(|s| s.name == row.name) {
            Some(held) => *held = row,
            None => self.sessions.push(row),
        }
        // A turn that ended moves its session: put the row back where `ended_at` says.
        self.sessions.sort_by(newest_turn_first);
        self.catalog.set_sessions(self.sessions.clone());
        self.refresh(sink);
    }

    /// One session left: its window is emptied and its window's stamp goes.
    fn drop_session(&mut self, name: &str, sink: &mut dyn Sink) {
        self.sessions.retain(|s| s.name != name);
        self.seeded.retain(|held| held.name != name);
        self.forget_session(name);
        self.catalog.set_sessions(self.sessions.clone());
        self.forget_copy(name);
        sink.forget(name);
        self.refresh(sink);
    }

    /// One transcript grew: the server's side of the comparison, and the
    /// front-end's chance to stamp what it just drew.
    fn announce_transcript(
        &mut self,
        session: &str,
        seq: i64,
        first: Option<i64>,
        sink: &mut dyn Sink,
    ) {
        // A range write below the end (a re-stamped head): owed the interval, not a
        // truncation; held is only rows drawn. `first` says the write named a range and
        // its start is the page above, which `ask_owed_range` reads from `held`.
        if first.is_some() {
            if let Some(mut held) = self.sync(session) {
                held.server = held.server.max(seq);
                self.write_sync(session, held);
            }
            if let Some(row) = self.sessions.iter_mut().find(|s| s.name == session) {
                row.transcript = row.transcript.max(seq);
            }
            return;
        }
        if self.sync(session).is_some_and(|held| seq < held.server) {
            self.forget_copy(session);
            sink.forget(session);
            self.declare_empty(session);
        }
        if let Some(mut held) = self.sync(session) {
            // A current window stays current: the events that drew the row came first.
            let current = held.drawn == Some(held.server);
            held.server = seq;
            if current
                && !self
                    .in_flight
                    .get(session)
                    .is_some_and(|state| state.fill.is_some())
            {
                held.drawn = Some(seq);
            }
            self.write_sync(session, held);
        }
        if let Some(row) = self.sessions.iter_mut().find(|s| s.name == session) {
            row.transcript = seq;
        }
    }

    /// Whether `id` is a refill this layer asked for and is still waiting on.
    ///
    /// # Invariant
    ///
    /// A refill's answer has already left `sync.fill` when its rows replay, so the
    /// history it restates is drawn: only a question still in flight is the one the
    /// window must not print.
    fn is_fill(&self, id: u64) -> bool {
        self.in_flight
            .values()
            .any(|state| state.fill.as_ref().is_some_and(|fill| fill.id == id))
    }

    /// Closes a refill's answer, so what arrived meanwhile can be applied on top.
    ///
    /// # Invariant
    ///
    /// An event is inside the reply when the answer replays it -- [`restated`] --
    /// or when it is numbered at or below the `as_of` the answer is a picture of;
    /// everything else is news and is applied in order. A refusal leaves the window
    /// behind, never "current", and restates nothing.
    fn settle_fill(
        &mut self,
        id: u64,
        ok: bool,
        message: &str,
        data: Option<&serde_json::Value>,
        sink: &mut dyn Sink,
    ) -> bool {
        let Some(name) = self
            .in_flight
            .iter()
            .find(|(_, state)| state.fill.as_ref().is_some_and(|f| f.id == id))
            .map(|(name, _)| name.clone())
        else {
            return false;
        };
        let Some(fill) = self
            .in_flight
            .get_mut(&name)
            .and_then(|state| state.fill.take())
        else {
            return true;
        };
        let Some(held) = self.sync(&name) else {
            return true;
        };
        self.results.remove(&id);
        let bounds = data
            .and_then(|data| {
                Some((
                    data.get("first_seq")?.as_i64()?,
                    data.get("through_seq")?.as_i64()?,
                    data.get("last_seq")?.as_i64()?,
                    data.get("as_of")?.as_u64()?,
                ))
            })
            .filter(|(first, through, last, _)| *first >= 1 && *through >= 0 && *through <= *last);
        let Some((first, through, last, as_of)) = bounds.filter(|_| ok) else {
            self.write_sync(
                &name,
                SyncRow {
                    blocked: true,
                    ..held
                },
            );
            sink.note(
                LineKind::Error,
                &format!("{name}: its transcript could not be fetched: {message}"),
            );
            for (_, event) in fill.buffered {
                self.handle_event(event, sink);
            }
            return true;
        };
        let created = held.created;
        // Read before the answer is taken apart: a page is one frame, and the rows
        // it holds are moved out of the fill below.
        let is_page = fill.page();
        // A whole fill is the window emptied and the answer all of it: the copy keeps
        // nothing it believed it held, because the answer is everything it holds now.
        let emptied = fill.kind == FillKind::Whole;
        if emptied {
            sink.clear(&name);
        }
        let mut page = Page::default();
        for (seq, event) in fill.rows {
            if seq < first as u64 || seq > through as u64 {
                continue;
            }
            if !emptied && held.holds(seq) {
                continue;
            }
            self.apply_row(sink, &name, seq, &event);
            if is_page {
                // The page's own sink is stamped first: a row it makes carries its row.
                page.row(&name, seq, &event);
                self.handle_event(event, &mut page);
            } else {
                self.handle_event(event, sink);
            }
        }
        match fill.kind {
            FillKind::Older => sink.older_page(&name, &page.rows),
            FillKind::Newer => sink.newer_page(&name, &page.rows),
            FillKind::Whole | FillKind::Tail => {}
        }
        // Read again: a row this answer drew may have announced a transcript, and
        // that word is newer than the one this fill began with.
        if let Some(mut ledger) = self.sync(&name) {
            if emptied {
                ledger.actual.clear();
            }
            ledger.server = ledger.server.max(last);
            // A newer page never moves the journal's watermark backwards.
            if fill.kind == FillKind::Newer {
                let current = ledger.drawn.unwrap_or(0);
                if through > current {
                    ledger.drawn = Some(through);
                }
            }
            if !is_page {
                if let Some(state) = self.in_flight.get_mut(&name) {
                    state.loaded = true;
                    if through == last {
                        state.snapshot_cursor = Some(as_of);
                    }
                }
                ledger.drawn = Some(through);
            }
            self.write_sync(&name, ledger);
            sink.landed(&name, created, through, first);
        }
        if !is_page && through == last {
            for event in fill.open {
                self.handle_event(event, sink);
            }
        }
        if through < last && !is_page {
            if let Some(state) = self.in_flight.get_mut(&name) {
                state.deferred.extend(fill.buffered);
            }
        } else {
            for (seq, event) in fill.buffered {
                if seq > as_of {
                    // Buffered too: recorded first, then drawn, like every row.
                    if row_of(&event)
                        && let Some(session) = event.session().map(str::to_owned)
                        && !self.apply_row(sink, &session, seq, &event)
                    {
                        continue;
                    }
                    self.handle_event(event, sink);
                }
            }
            if !is_page
                && !self.holed
                && let Some(mut ledger) = self.sync(&name)
            {
                ledger
                    .actual
                    .insert_run(last.saturating_add(1), ledger.server);
                ledger.drawn = Some(ledger.server);
                self.write_sync(&name, ledger);
            }
        }
        true
    }

    /// The status line: server facts only, never a "current session".
    /// See `docs/notes/client-lib.md`.
    pub fn refresh(&self, sink: &mut dyn Sink) {
        sink.layout(&self.layout());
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
        for note in [&self.build_note, &self.home_note].into_iter().flatten() {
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
        self.results.clear();
        self.attempts = attempts;
        // Nothing that was in flight will be answered: the stream it was read
        // from is gone, and the next dial starts a new one.
        self.cursor = None;
        for state in self.in_flight.values_mut() {
            state.fill = None;
            // Nothing in flight will be answered, so its page does not land: the
            // rows are already in the copy.
            state.deferred.clear();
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

    /// What the front-end's own journal holds for one session, told once per
    /// declaration.
    ///
    /// # Invariant
    ///
    /// The front-end is the only one who knows this: it is the length of a
    /// journal this layer never reads. Saying it here is what lets the greeting
    /// compare two numbers instead of shipping the transcript.
    ///
    /// # Invariant
    ///
    /// Where the window ends, never what it holds: the rows the copy holds are
    /// written by the two places that know them -- `apply_row`, for a row just handed
    /// over, and `note_landed`, for the range the drawing says it shows. A range
    /// invented from a fill is one the drawing may not have, and every re-sent row
    /// beyond it is then drawn a second time.
    pub fn declare_drawn(&mut self, name: &str, created: i64, drawn: i64, floor: Option<i64>) {
        let Some(mut held) = self.sync(name) else {
            return;
        };
        if held.created != created || drawn > held.server {
            // A different transcript under the same name: what was held belongs to
            // the old one and goes with it.
            held.actual.clear();
            held.drawn = Some(0);
            if let Some(state) = self.in_flight.get_mut(name) {
                state.loaded = false;
            }
            self.write_sync(name, held);
            return;
        }
        // The journal just drew these rows: what a window draws, the copy has.
        if let Some(floor) = floor.filter(|floor| *floor >= 1 && *floor <= drawn) {
            held.actual.clear();
            held.actual.insert_run(floor, drawn);
        }
        if let Some(state) = self.in_flight.get_mut(name) {
            state.loaded = true;
        }
        // A journal's run wants the rows the server has after it: the window is
        // drawn from the copy, not stopped short of it.
        held.drawn = Some(drawn);
        self.write_sync(name, held);
    }

    /// The sessions whose window is behind the server, and the row a refill
    /// would start at.
    ///
    /// # Invariant
    ///
    /// Names, never sends: what is behind is decided here, but *when* it is
    /// fetched belongs to the front-end that is about to draw the window. A
    /// session nobody reads costs nothing, which is the whole point of a
    /// greeting that states stamps instead of content.
    pub fn behind(&self) -> Vec<(String, i64)> {
        self.session_names()
            .into_iter()
            .filter_map(|name| self.behind_one(&name).map(|from| (name, from)))
            .collect()
    }

    /// Where a refill of one window would start, or `None` when it is current.
    pub fn behind_one(&self, name: &str) -> Option<i64> {
        self.behind_here(name)
    }

    fn behind_here(&self, name: &str) -> Option<i64> {
        let held = self.sync(name)?;
        if self
            .in_flight
            .get(name)
            .is_some_and(|state| state.fill.is_some())
            || held.blocked
        {
            return None;
        }
        // The copy against the server's own interval `[1, server]`, not the row the
        // drawing happens to end on: the copy is the server's state, and what is
        // owed is what the two intervals do not share.
        let (lo, hi) = held.actual.bounds();
        if hi == 0 {
            return Some(1);
        }
        if hi < held.server {
            return Some(hi + 1);
        }
        // Below the copy is owed too, but a tail fill cannot say it: the front-end
        // asks for that page (`wants_older`), and this answers the row above only.
        let _ = lo;
        None
    }

    /// Where a window's rows end, and nothing else.
    ///
    /// # Invariant
    ///
    /// Never what the copy *holds*: the report was drawn a frame before it is read, so
    /// a fill that landed in between would be forgotten here. `held` is written by
    /// `apply_row` for a row handed over and by `trim_held` for the rows an interval
    /// took away. Rewriting it from a report drew one row twice and lost a fill's rows.
    pub(crate) fn note_landed(&mut self, name: &str, first: i64, last: i64) {
        let Some(mut held) = self.sync(name) else {
            return;
        };
        if first <= 0 || last < first {
            held.actual.clear();
            held.drawn = Some(0);
            held.blocked = false;
            // Nobody has stated an interval any more: a window that holds no row
            // wants whatever the server has, and the interval of the frame before it
            // emptied is not it. Left standing, that interval refuses every row of
            // the refill outside it -- a restart showed a few blocks of one turn and
            // dropped the calls, the reasoning and everything older.
            held.expected = (0, 0);
            if let Some(state) = self.in_flight.get_mut(name) {
                state.loaded = false;
            }
            self.write_sync(name, held);
            return;
        }
        held.drawn = Some(last);
        // The interval the window draws is the window's own statement, and `actual`
        // is exactly that: the rows it is looking at. Nothing else writes it.
        held.actual.clear();
        held.actual.insert_run(first, last);
        self.write_sync(name, held);
    }

    /// The client's ledger for one session: the row the copy holds, and nothing else.
    ///
    /// # Invariant
    ///
    /// The copy is the state, so this is the only way to read it. A second copy in
    /// memory could disagree with the file, and a restart would then read the stale
    /// one; every question about what is owed is asked of this row. See [`SyncRow`].
    pub fn sync(&self, name: &str) -> Option<SyncRow> {
        let store = self.store.as_ref()?;
        let row = store.sync_row(name).ok()??;
        Some(SyncRow::from_values(row))
    }

    /// Removes a session's rows from the copy.
    ///
    /// # Invariant
    ///
    /// The copy is the client's, so the client writes it and the client removes from
    /// it. The front-end is told the same news to drop its drawing; it does not own
    /// the rows.
    fn forget_copy(&self, name: &str) {
        let Some(store) = self.store.as_ref() else {
            return;
        };
        if let Some((id, _)) = store.session_by_name(name) {
            let _ = store.remove_session(id);
        }
    }

    /// Trims the copy to the row a window ends at.
    ///
    /// # Invariant
    ///
    /// The cut is the row the window ends at: rows above it were drawn after the last
    /// one the copy accounts for, so they are not the copy's.
    fn rewind_copy(&self, name: &str) -> Option<u64> {
        let store = self.store.as_ref()?;
        let (_, seq) = self.stamp_of(name)?;
        let (id, _) = store.session_by_name(name)?;
        let _ = store.trim_above(id, seq);
        Some(seq as u64)
    }

    /// What a window has drawn, and of which session: the rows are the authority.
    ///
    /// # Invariant
    ///
    /// Read from the copy, never kept beside it: `sessions` says which row a name is
    /// and `messages` says where its transcript ends.
    pub fn stamp_of(&self, window: &str) -> Option<(i64, i64)> {
        let store = self.store.as_ref()?;
        let (id, created) = store.session_by_name(window)?;
        let newest = store.newest(id).ok()?;
        Some((created, newest))
    }

    /// The oldest transcript row a window holds.
    pub fn floor_of(&self, window: &str) -> Option<i64> {
        let store = self.store.as_ref()?;
        let (id, _) = store.session_by_name(window)?;
        let floor = store.oldest(id).ok()?;
        (floor > 0).then_some(floor)
    }

    /// The rows a window holds above `before`, newest first, at most `count`.
    pub fn events(&self, window: &str, before: u64, count: usize) -> Vec<(u64, Event)> {
        let Some(store) = self.store.as_ref() else {
            return Vec::new();
        };
        let Some((id, _)) = store.session_by_name(window) else {
            return Vec::new();
        };
        store
            .rows_before(id, before as i64, count)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(seq, display)| {
                serde_json::from_str::<Event>(&display)
                    .ok()
                    .map(|event| (seq as u64, event))
            })
            .collect()
    }

    /// Writes one session's ledger back, as the row it is.
    ///
    /// # Invariant
    ///
    /// Read, change, write: the change is made to a row the caller has just read, so a
    /// number another path wrote in between is the one written back with it, never a
    /// stale value laid over it.
    fn write_sync(&self, name: &str, row: SyncRow) {
        if let Some(store) = self.store.as_ref()
            && let Err(e) = store.save_sync(name, row.into_values())
        {
            eprintln!("client could not write a sync row for {name}: {e}");
        }
    }

    /// Every name this client holds a ledger for.
    pub fn session_names(&self) -> Vec<String> {
        self.sessions.iter().map(|row| row.name.clone()).collect()
    }

    pub(crate) fn expected_of(&self, name: &str) -> (i64, i64) {
        self.sync(name).map(|held| held.expected).unwrap_or((0, 0))
    }

    /// The interval the copy holds, `(0, 0)` when it holds nothing.
    pub(crate) fn held_of(&self, name: &str) -> (i64, i64) {
        self.sync(name)
            .map(|held| held.actual.bounds())
            .unwrap_or((0, 0))
    }

    /// States the interval the view wants, and answers whether it moved.
    ///
    /// # Invariant
    ///
    /// Moved by the view's own rule and never by a row arriving: the caller decides
    /// with the viewport, the step and the margin, so a new row inside the interval
    /// costs no trim and no fill. See `crates/client/src/runtime.rs`.
    pub(crate) fn note_expected(&mut self, name: &str, first: i64, last: i64) -> bool {
        let Some(mut held) = self.sync(name) else {
            return false;
        };
        let want = (first.max(1), last.max(first));
        if want == held.expected {
            return false;
        }
        held.expected = want;
        self.write_sync(name, held);
        true
    }

    /// Drops the rows the interval no longer covers, on both sides.
    ///
    /// # Invariant
    ///
    /// The same interval the window was told to trim to, applied to the copy: what the
    /// drawing dropped is what the copy stops believing it holds, or the rows would be
    /// believed present and never asked for again.
    pub(crate) fn trim_held(&mut self, name: &str, first: i64, last: i64) {
        let Some(mut held) = self.sync(name) else {
            return;
        };
        let before = held.actual;
        held.actual.retain(first, last);
        if held.actual != before {
            self.write_sync(name, held);
        }
    }

    /// Declares that this front-end holds nothing of the session: an empty journal,
    /// so the whole transcript is owed.
    ///
    /// # Invariant
    ///
    /// A window with no record is behind by everything, never "in sync": a session
    /// that ran before this window existed is exactly what the operator came to read.
    pub fn declare_empty(&mut self, name: &str) {
        let Some(mut held) = self.sync(name) else {
            return;
        };
        held.drawn = Some(0);
        held.actual.clear();
        held.blocked = false;
        if let Some(state) = self.in_flight.get_mut(name) {
            state.loaded = false;
            state.fill = None;
        }
        self.write_sync(name, held);
    }

    /// Asks the server for one window's missing rows; `None` when nothing is
    /// owed or there is no link.
    ///
    /// # Invariant
    ///
    /// Never echoes: it is the window's own question, not the operator's line. Its
    /// rows arrive as the events that drew them live, so a refill looks like a stream.
    pub(crate) fn needs_restore(&self, name: &str) -> bool {
        self.sync(name).is_some()
            && !self
                .in_flight
                .get(name)
                .is_some_and(|state| state.loaded || state.fill.is_some())
    }

    pub(crate) fn visible_floor(&self, name: &str, rows: usize) -> i64 {
        self.sync(name)
            .map(|held| held.server.saturating_sub(rows.max(1) as i64 - 1).max(1))
            .unwrap_or(1)
    }

    pub(crate) fn extend_drawn(&mut self, name: &str, created: i64, first: i64, through: i64) {
        let Some(mut held) = self.sync(name) else {
            return;
        };
        if held.created != created {
            return;
        }
        let before = held.actual;
        held.actual.insert_run(first, through);
        if held.actual != before {
            self.write_sync(name, held);
        }
    }

    pub fn ask_transcript(&mut self, name: &str, room: usize) -> Option<ClientMessage> {
        let held = self.sync(name)?;
        let loaded = self.in_flight.get(name).is_some_and(|state| state.loaded);
        if self
            .in_flight
            .get(name)
            .is_some_and(|state| state.fill.is_some())
            || held.blocked
        {
            return None;
        }
        // One page, never a transcript: the rows a pane can draw, or the tail after.
        let room = room.max(1) as i64;
        let range = if loaded {
            let from = self.behind_one(name)?;
            format!("{from}:{}", from.saturating_add(room - 1))
        } else {
            format!("-{room}:")
        };
        let kind = match loaded {
            true => FillKind::Tail,
            false => FillKind::Whole,
        };
        self.begin_fill(name, range, kind)
    }

    /// Whether a refill of this window is already on its way.
    ///
    /// # Invariant
    ///
    /// Asked by a caller whose request was refused for that reason alone: a fill
    /// answers the page it was asked for, and the caller's own request waits for it.
    pub fn waiting(&self, name: &str) -> bool {
        self.in_flight
            .get(name)
            .is_some_and(|state| state.fill.is_some())
    }

    /// Asks the server for the page of rows just above the oldest one the window
    /// holds, sized by what a pane can draw.
    ///
    /// # Invariant
    ///
    /// One page, and only when there is something above the floor: a window whose
    /// floor is the transcript's first row is owed nothing, and asking again would
    /// be a request the answer could not change.
    /// A page of the past, anchored at the row the window is short of.
    ///
    /// # Invariant
    ///
    /// The page *ends* at `floor - 1`, the one row above the oldest the window
    /// holds: that row is the window's own fact, and it is what the request is
    /// anchored on. `history` is how much further back this page reaches -- a
    /// prefetch, never a count of rows the pane still needs: one row can draw
    /// twenty on the screen, and a folded block draws eight as one. See
    /// `docs/notes/client-lib.md`.
    pub fn ask_older(&mut self, name: &str, before: i64, history: usize) -> Option<ClientMessage> {
        let held = self.sync(name)?;
        if self
            .in_flight
            .get(name)
            .is_some_and(|state| state.fill.is_some())
            || held.blocked
        {
            return None;
        }
        let oldest = if before > 0 {
            before
        } else {
            held.held_floor().or_else(|| held.floor())?
        };
        let above = oldest.saturating_sub(1);
        if above < 1 {
            return None;
        }
        let reach = above.saturating_sub(history.max(1) as i64 - 1).max(1);
        self.begin_fill(name, format!("{reach}:{above}"), FillKind::Older)
    }

    /// Fetches the rows a range-write `Transcript` announced and the copy lacks.
    ///
    /// # Invariant
    ///
    /// One interval has no hole, so a re-stamped head leaves nothing to fetch here:
    /// the rows below the copy come back through the interval it states. Kept as the
    /// caller's question, with one answer.
    pub fn ask_owed_range(&mut self, _name: &str) -> Option<ClientMessage> {
        None
    }

    /// Asks the server for the page of rows just below the newest one a window
    /// holds, sized by what a pane can draw.
    ///
    /// # Invariant
    ///
    /// One page, and only for a window that has one already: a window nobody has
    /// filled holds nothing, and the *tail* -- not the transcript's first rows -- is
    /// what it is owed. Nothing is asked once the window reaches the server's own
    /// end. The page is anchored at the row after the window's newest one, which is
    /// the window's own fact. See `docs/notes/client-lib.md`.
    pub fn ask_newer(&mut self, name: &str, after: i64, room: usize) -> Option<ClientMessage> {
        let mut held = self.sync(name)?;
        if self
            .in_flight
            .get(name)
            .is_some_and(|state| state.fill.is_some() || !state.loaded)
            || held.blocked
        {
            return None;
        }
        let seq = held.drawn?;
        // A window that reaches less than the copy believed lost rows to eviction.
        if after > 0 && after < seq {
            held.actual.cut_above(after);
            held.drawn = Some(after);
            self.write_sync(name, held);
        }
        let after = if after > 0 { after } else { seq };
        let held = self.sync(name)?;
        if after >= held.server {
            return None;
        }
        let from = after + 1;
        let through = (after + room.max(1) as i64).min(held.server);
        self.begin_fill(name, format!("{from}:{through}"), FillKind::Newer)
    }

    /// Sends one `get_trajectory` refill and remembers what the window is owed.
    fn begin_fill(&mut self, name: &str, range: String, kind: FillKind) -> Option<ClientMessage> {
        if !self.connected || self.catalog.command("get_trajectory").is_none() {
            return None;
        }
        let id = self.next_id();
        let mut args = protocol::Args::new();
        // The rows a window draws, and where the transcript stood: a refill, not a read.
        args.insert("range".to_string(), range);
        args.insert("session".to_string(), name.to_string());
        args.insert("replay".to_string(), "true".to_string());
        let state = self.in_flight.entry(name.to_string()).or_default();
        state.fill = Some(Fill {
            id,
            buffered: std::mem::take(&mut state.deferred),
            rows: std::collections::BTreeMap::new(),
            open: Vec::new(),
            kind,
        });
        Some(ClientMessage::Command {
            id,
            name: "get_trajectory".to_string(),
            args,
            skill: None,
        })
    }

    /// Sends one line of prose: SPEC's UI expands it to `send_message`.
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
        self.dispatch_command(head, spec, args, typed, echo, sink)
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
        echo: Echo<'_>,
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
            let session = spec
                .args
                .iter()
                .find(|a| a.kind.as_deref() == Some("session"))
                .and_then(|a| args.word(&a.name));
            self.show(sink, &echo, &typed, session);
            self.row(
                sink,
                LineKind::Error,
                &format!(
                    "{head} is missing required argument(s): {}; it takes {}",
                    missing.join(", "),
                    crate::commands::signature(Some(&spec)),
                ),
            );
            return Submission::Rejected;
        }
        // SPEC's `Cmd.skill`: what the call stated wins; the row's skill is the default.
        let mut args = args;
        let skill = args
            .remove("skill")
            .and_then(|value| value.as_str().map(str::to_string))
            .or_else(|| spec.skill.clone());
        let id = self.next_id();
        self.unconfirmed.push((id, typed));
        Submission::Send(ClientMessage::Command {
            id,
            name: head,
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
        self.dispatch_command(name, spec, args, typed, Echo::Command, sink)
    }

    /// Says a command is not one this server publishes, and what it does publish.
    fn unknown_command(&self, head: &str, sink: &mut dyn Sink) {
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
            // A refill never sent is not in flight: left set, it never settles.
            for state in self.in_flight.values_mut() {
                if state.fill.as_ref().is_some_and(|fill| fill.id == *id) {
                    state.fill = None;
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
            protocol::Operation::DeleteSession { .. } => {
                let id = self.next_id();
                Submission::Send(ClientMessage::Operation { id, operation })
            }
            protocol::Operation::StickySession { .. }
            | protocol::Operation::RenderSession { .. }
            | protocol::Operation::SelectSession { .. } => Submission::Local,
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
            | "monitor_seq"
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
    // The reading order, and a folded header shows only its head: what the session is
    // spending right now first, because those are the figures a step changes, then
    // what it is doing, then what it is.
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
        "keep_alive {}",
        if session.keep_alive { "on" } else { "off" }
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
    parts.push(format!("seq {}", session.transcript));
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
        _ => None,
    }
}

/// Whether a refill's answer already carries this event.
///
/// # Invariant
///
/// Only the kinds `get_trajectory --replay true` replays: the rows a window drew, the
/// parts still streaming under them, and where the transcript ends (`last_seq`). A
/// session row, a status, a usage reading and a deletion are no part of a
/// transcript, so an answer never carries them -- and dropping one because it was
/// numbered before the answer would lose it for good.
fn row_of(event: &Event) -> bool {
    matches!(
        event,
        Event::Response(_) | Event::ToolCall(_) | Event::ToolAnswer(_)
    )
}

fn restated(event: &Event) -> bool {
    match event {
        Event::Response(_)
        | Event::ToolCall(_)
        | Event::ToolAnswer(_)
        | Event::Transcript { .. } => true,
        _ => false,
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

/// A reader's ISO 8601 reset stamp as `MM-DD HH:MM` in UTC, the short form the
/// quota row has room for. An unrecognised spelling stays unstated rather than
/// printing a time nobody can trust.
fn short_reset(stamp: &str) -> Option<String> {
    let bytes = stamp.as_bytes();
    if bytes.len() < 16
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
        || bytes[13] != b':'
    {
        return None;
    }
    let month = std::str::from_utf8(&bytes[5..7]).ok()?;
    let day = std::str::from_utf8(&bytes[8..10]).ok()?;
    let hour = std::str::from_utf8(&bytes[11..13]).ok()?;
    let minute = std::str::from_utf8(&bytes[14..16]).ok()?;
    if [month, day, hour, minute]
        .iter()
        .any(|s| !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("{month}-{day} {hour}:{minute}"))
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
            ServerMessage::Event { event, .. } | ServerMessage::Row { event, .. } => event,
            // A kind this build does not know: printed as it arrived, never
            // attributed to a session; `--json` gets the bytes.
            ServerMessage::Unknown { event, .. } => {
                println!("{}", serde_json::to_string(&event)?);
                continue;
            }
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
            message,
            ..
        } = &event
        {
            if *rid == id {
                return if *ok {
                    Ok(())
                } else {
                    anyhow::bail!("{message}")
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
}

impl DialFailure {
    pub fn message(&self) -> String {
        match self {
            DialFailure::Fatal(e) | DialFailure::NoListener(e) | DialFailure::Temporary(e) => {
                e.to_string()
            }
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

    let msg = decode_server(&greeting)
        .map_err(|e| DialFailure::Temporary(anyhow!(unreadable_greeting(&greeting, &e))))?;
    if let ServerMessage::Denied { reason } = &msg {
        return Err(DialFailure::Fatal(anyhow!(
            "server refused the connection: {reason}"
        )));
    }
    Ok((Link { sink: wire, stream }, Greeting(msg)))
}

/// The one spelling of a refusal: a front-end reads `NoListener` as "start a
/// server", never as a retry.
fn no_listener(addr: SocketAddr) -> DialFailure {
    DialFailure::NoListener(anyhow!("nothing is listening at {addr}"))
}

/// Why a greeting could not be read, naming the build on each side.
///
/// # Invariant
///
/// One field of the raw bytes and nothing else: two builds whose messages have
/// diverged keep the same protocol version, so the refusal has to say *which*
/// builds met or the reader is left with a decoder's complaint. Never a second
/// parser -- a greeting that is not JSON at all answers with what the decoder said.
fn unreadable_greeting(raw: &[u8], error: &serde_json::Error) -> String {
    let server = serde_json::from_slice::<serde_json::Value>(raw)
        .ok()
        .and_then(|json| {
            json.pointer("/v/server/build")
                .and_then(|build| build.as_str())
                .map(str::to_owned)
        });
    match server {
        // A pair is one protocol (SPEC): a build is the diagnosis, never the rule.
        Some(build) if build != protocol::BUILD => format!(
            "the server runs build {build}, this window is build {}, and its greeting could \
             not be read: {error}. Compare the protocol both report (`gongga-cli --version`): \
             a window and a server on different protocols cannot read each other.",
            protocol::BUILD
        ),
        Some(build) => format!(
            "the server answers as build {build}, the same as this window, and its greeting \
             still could not be read: {error}"
        ),
        None => format!("decoding server greeting: {error}"),
    }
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
        build: protocol::BUILD.to_string(),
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

/// What a home says its key is: `server.key` first, then a `[server] key` a home
/// written before that still has.
///
/// # Invariant
///
/// One reader for both questions -- "what do I present" and "is anything
/// there" -- so the two can never disagree about which key a home means.
pub(crate) fn key_from_home(home: &Path) -> Option<String> {
    let written = std::fs::read_to_string(home.join("server.key"))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|v| !v.is_empty());
    written.or_else(|| config_in(home, |c| c.server.as_ref().and_then(|s| s.key.clone())))
}

#[derive(serde::Deserialize)]
struct FileConfig {
    server: Option<FileServer>,
}

#[derive(serde::Deserialize)]
struct FileServer {
    bind: Option<String>,
    key: Option<String>,
}

fn config_value(args: &Connection, pick: impl Fn(&FileConfig) -> Option<String>) -> Option<String> {
    config_in(&home_dir(args.home.as_deref()), pick)
}

fn config_in(home: &Path, pick: impl Fn(&FileConfig) -> Option<String>) -> Option<String> {
    let text = std::fs::read_to_string(home.join("config.toml")).ok()?;
    let cfg: FileConfig = toml::from_str(&text).ok()?;
    pick(&cfg)
}
