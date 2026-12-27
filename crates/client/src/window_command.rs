//! The commands the window runs itself, against its own state.
//!
//! See `docs/notes/tui-command.md`.

use std::net::SocketAddr;

use crate::protocol::{self, Args, CommandSpec, SelectGesture};
use crate::window_select::Selection;
use crate::window_state::{self as state, BlockSize, BoxEdge, State};
use crate::{LineKind, Sink};

/// What one client command did.
pub enum Done {
    /// Answered here; nothing to dial.
    Local,
    /// `connect_server`: the address this window dials from now on.
    Moved(SocketAddr),
}

/// The spec of the command this line names, when the window runs it itself.
pub fn spec(name: &str) -> Option<CommandSpec> {
    protocol::client_commands()
        .into_iter()
        .find(|spec| spec.name == name)
}

/// Whether a line's head is one of the window's own commands.
pub fn handles(name: &str) -> bool {
    spec(name).is_some()
}

/// Runs one of the window's own commands.
///
/// # Invariant
///
/// A command is one name and one object of fields; a line only spells it, and what
/// the caller left open is filled here, once. Every answer is appended below its
/// command, the way an answer to a line the server ran is: SPEC's row is the last
/// command and its result, not a log. Nothing here dials, except the one command
/// whose whole meaning is an address.
pub fn run(
    client: &mut crate::Client,
    state: &mut State,
    name: &str,
    mut args: Args,
    sink: &mut dyn Sink,
) -> Done {
    state.sticky().fill(spec(name).as_ref(), &mut args);
    let args = &args;
    match name {
        "connect_server" => connect(client, state, args, sink),
        // The process is the server: a window cannot draw it, so say where to
        // type it.
        "serve" => {
            client.answer(
                LineKind::Error,
                &format!(
                    "serve takes over the process; run it in a shell: `{} serve <port>`",
                    crate::typed_name()
                ),
                sink,
            );
            Done::Local
        }
        "set_render" => render(client, state, args, sink),
        "set_client_session" => client_session(client, state, args, sink),
        "set_render_session" => render_session(client, state, args, sink),
        "set_outline_mark" => outline_mark(client, args, sink),
        "jump_to" => jump(client, args, sink),
        "set_sticky" => {
            let kind = args.word("type").unwrap_or_default().to_string();
            let Some(value) = args.word("value").map(str::to_string) else {
                client.answer(
                    LineKind::Error,
                    &format!(
                        "set_sticky is missing required argument(s): value; it takes {}",
                        crate::commands::signature(spec(name).as_ref()),
                    ),
                    sink,
                );
                return Done::Local;
            };
            // An entry no argument declares can never take effect: refused, unless
            // no catalog has arrived to prove it wrong.
            let kinds = crate::commands::sticky_kinds(&client.commands());
            if !kinds.is_empty() && !kinds.contains(&kind) {
                client.answer(
                    LineKind::Error,
                    &format!(
                        "{kind:?} is not a type any published argument declares, so no \
                         sticky entry can use it; the types are: {}",
                        kinds.join(", ")
                    ),
                    sink,
                );
                return Done::Local;
            }
            write_sticky(client, state, &kind, &value, sink);
            Done::Local
        }
        "del_sticky" => {
            let kind = args.word("type").unwrap_or_default().to_string();
            match state.del_sticky(&kind) {
                Ok(true) => {
                    client.answer(LineKind::Result, &format!("sticky {kind} cleared"), sink);
                    forget(client, state, &kind, sink);
                }
                Ok(false) => client.answer(
                    LineKind::Error,
                    &format!("no sticky argument named {kind:?}"),
                    sink,
                ),
                Err(e) => client.answer(LineKind::Error, &format!("could not save: {e}"), sink),
            }
            Done::Local
        }
        // Published as a client command this build cannot run: say so.
        other => {
            client.answer(
                LineKind::Error,
                &format!(
                    "{other:?} is a client command, but this window has no handler for it: \
                     the two are from different builds"
                ),
                sink,
            );
            Done::Local
        }
    }
}

/// `connect_server`: the address this window dials from now on.
fn connect(
    client: &mut crate::Client,
    state: &mut State,
    args: &Args,
    sink: &mut dyn Sink,
) -> Done {
    let port = args.word("port").unwrap_or_default();
    let ip = args.word("ip");
    let addr = match crate::server_address(ip, port) {
        Ok(addr) => addr,
        Err(e) => {
            client.answer(LineKind::Error, &format!("{e}"), sink);
            return Done::Local;
        }
    };
    // Saved before the window is told, so a redial at once reads the new
    // address rather than the old one.
    match state.remember(addr) {
        Ok(()) => {
            client.answer(
                LineKind::Result,
                &format!("server is {addr}; reconnecting"),
                sink,
            );
            Done::Moved(addr)
        }
        Err(e) => {
            client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
            Done::Local
        }
    }
}

/// `set_render`: how tall a block may get, and the margin around it.
///
/// # Invariant
///
/// A value that does not parse saves nothing, and no argument at all is a read of
/// the setting rather than a reset of it.
fn render(client: &mut crate::Client, state: &mut State, args: &Args, sink: &mut dyn Sink) -> Done {
    let size = args.word("block_size");
    let edge = args.word("box_edge");
    let outline = args.word("outline_width");
    if size.is_none() && edge.is_none() && outline.is_none() {
        client.answer(
            LineKind::Result,
            &format!(
                "render block_size = {}, box_edge = {}, outline_width = {}",
                state.block_size().0,
                state.box_edge().0,
                state.outline_width().0
            ),
            sink,
        );
        return Done::Local;
    }
    // All parsed before any is saved: half of a setting that does not parse
    // is a value nobody asked for.
    let size = match size.map(|raw| BlockSize::parse(raw)).transpose() {
        Ok(size) => size,
        Err(e) => {
            client.answer(LineKind::Error, &e, sink);
            return Done::Local;
        }
    };
    let edge = match edge.map(|raw| BoxEdge::parse(raw)).transpose() {
        Ok(edge) => edge,
        Err(e) => {
            client.answer(LineKind::Error, &e, sink);
            return Done::Local;
        }
    };
    let outline = match outline
        .map(|raw| state::OutlineWidth::parse(raw))
        .transpose()
    {
        Ok(outline) => outline,
        Err(e) => {
            client.answer(LineKind::Error, &e, sink);
            return Done::Local;
        }
    };
    if let Some(size) = size
        && let Err(e) = state.set_block_size(size)
    {
        client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
        return Done::Local;
    }
    if let Some(edge) = edge
        && let Err(e) = state.set_box_edge(edge)
    {
        client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
        return Done::Local;
    }
    if let Some(outline) = outline
        && let Err(e) = state.set_outline_width(outline)
    {
        client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
        return Done::Local;
    }
    client.answer(
        LineKind::Result,
        &format!(
            "render block_size = {}, box_edge = {}, outline_width = {}",
            state.block_size().0,
            state.box_edge().0,
            state.outline_width().0
        ),
        sink,
    );
    Done::Local
}

/// `set_outline_mark`: this client's key mark for one outline node.
fn outline_mark(client: &mut crate::Client, args: &Args, sink: &mut dyn Sink) -> Done {
    let Some(session) = named_session(client, args, sink) else {
        return Done::Local;
    };
    let Some(index) = node_index(client, args, sink) else {
        return Done::Local;
    };
    // The argument is a bool on the wire; a typed line may still spell its word.
    let marked = match args.value("marked") {
        None => true,
        Some(value) => match value.as_bool() {
            Some(marked) => marked,
            None => match value.as_str().map(state::parse_show) {
                Some(Ok(marked)) => marked,
                _ => {
                    client.answer(LineKind::Error, "marked wants true or false", sink);
                    return Done::Local;
                }
            },
        },
    };
    match client.set_outline_mark(&session, index, marked, sink) {
        Ok(()) => client.answer(
            LineKind::Result,
            &format!("outline mark {session} row {index} = {marked}"),
            sink,
        ),
        Err(e) => client.answer(LineKind::Error, &format!("could not save: {e}"), sink),
    }
    Done::Local
}

/// `jump_to`: place one session's events at a transcript row.
fn jump(client: &mut crate::Client, args: &Args, sink: &mut dyn Sink) -> Done {
    let Some(session) = named_session(client, args, sink) else {
        return Done::Local;
    };
    let Some(index) = node_index(client, args, sink) else {
        return Done::Local;
    };
    client.jump_to(&session, index);
    client.answer(
        LineKind::Result,
        &format!("jump {session} to row {index}"),
        sink,
    );
    Done::Local
}

/// The transcript row a line names, or a refusal said.
fn node_index(client: &mut crate::Client, args: &Args, sink: &mut dyn Sink) -> Option<i64> {
    let index = match args.value("index") {
        Some(value) => match value.as_i64() {
            Some(index) => Some(index),
            None => value
                .as_str()
                .and_then(|raw| raw.trim().parse::<i64>().ok()),
        },
        None => None,
    };
    match index {
        Some(index) if index >= 1 => Some(index),
        _ => {
            client.answer(
                LineKind::Error,
                "index wants a transcript row number, 1 or above",
                sink,
            );
            None
        }
    }
}

/// The session a window command names, or a refusal said: an empty name is no session.
fn named_session(client: &mut crate::Client, args: &Args, sink: &mut dyn Sink) -> Option<String> {
    let name = args.word("session").unwrap_or_default().to_string();
    if name.is_empty() {
        client.answer(
            LineKind::Error,
            "name a session, or set a sticky session first",
            sink,
        );
        return None;
    }
    Some(name)
}

/// `set_client_session`: whether one session belongs to this client, and is drawn.
///
/// # Invariant
///
/// One config, one answer: both flags come from one JSON object and one line
/// reports what they are now, so membership and window cannot disagree. `show`
/// follows [`set_render_session`] -- showing makes the session sticky, hiding
/// clears it when it was sticky.
fn client_session(
    client: &mut crate::Client,
    state: &mut State,
    args: &Args,
    sink: &mut dyn Sink,
) -> Done {
    let Some(name) = named_session(client, args, sink) else {
        return Done::Local;
    };
    let (client_mark, show) = match args.value("config") {
        None => (None, None),
        Some(value) => match parse_client_config(value) {
            Ok(parsed) => parsed,
            Err(e) => {
                client.answer(LineKind::Error, &e, sink);
                return Done::Local;
            }
        },
    };
    if let Some(mark) = client_mark {
        if let Err(e) = state.set_client(&name, mark) {
            client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
            return Done::Local;
        }
    }
    if let Some(visible) = show {
        if let Err(e) = state.set_shown(&name, visible) {
            client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
            return Done::Local;
        }
        let saved = if visible {
            set_session_sticky(client, state, &name)
        } else if state.sticky().get("session") == Some(&name) {
            state.del_sticky("session").map(|_| ())
        } else {
            Ok(())
        };
        if let Err(e) = saved {
            client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
            return Done::Local;
        }
    }
    let body = format!(
        "client {name} = {}; render {name} = {}",
        state.is_client(&name),
        state.is_shown(&name)
    );
    client.answer(LineKind::Result, &body, sink);
    Done::Local
}

/// The two flags of `ClientSessionConfig`, as an update: only what was written.
fn parse_client_config(value: &serde_json::Value) -> Result<(Option<bool>, Option<bool>), String> {
    let object = value.as_object().ok_or_else(|| {
        format!(
            "config is a JSON object; it takes {}",
            crate::commands::signature(spec("set_client_session").as_ref())
        )
    })?;
    let mut client = None;
    let mut show = None;
    for (key, value) in object {
        let flag = match value.as_bool() {
            Some(flag) => flag,
            None => return Err(format!("config.{key} is {value}, not true or false")),
        };
        match key.as_str() {
            "client" => client = Some(flag),
            "show" => show = Some(flag),
            other => {
                return Err(format!(
                    "no config field {other:?}; it takes client and show"
                ));
            }
        }
    }
    Ok((client, show))
}

/// `set_render_session`: whether one session is drawn beside the list.
fn render_session(
    client: &mut crate::Client,
    state: &mut State,
    args: &Args,
    sink: &mut dyn Sink,
) -> Done {
    let Some(name) = named_session(client, args, sink) else {
        return Done::Local;
    };
    let Some(raw) = args.word("show") else {
        let show = state.is_shown(&name);
        client.answer(LineKind::Result, &format!("render {name} = {show}"), sink);
        return Done::Local;
    };
    match state::parse_show(raw) {
        Ok(show) => write_session(client, state, &name, show, false, sink),
        Err(e) => client.answer(LineKind::Error, &e, sink),
    }
    Done::Local
}

/// Answers one of the window's own gestures.
///
/// # Invariant
///
/// A gesture ends where the command that says the same thing ends:
/// `StickySession` is `set_sticky session` and `RenderSession` is
/// `set_render_session`. `solo` is the part a typed line cannot ask for:
/// `write_session` applies it where the shown set is written, so a gesture
/// costs one file write and one line. `delete_session` is the command layer's.
/// See `docs/notes/tui-command.md`.
pub fn operate(
    client: &mut crate::Client,
    state: &mut State,
    selection: &mut Selection,
    operation: protocol::Operation,
    sink: &mut dyn Sink,
) -> crate::Submission {
    match operation {
        protocol::Operation::StickySession { session } => {
            if let Err(error) = set_session_sticky(client, state, &session) {
                client.answer(LineKind::Error, &format!("could not save: {error}"), sink);
            } else {
                client.answer(
                    LineKind::Result,
                    &format!("sticky session = {session}"),
                    sink,
                );
            }
            crate::Submission::Local
        }
        protocol::Operation::RenderSession {
            session,
            show,
            solo,
        } => {
            write_session(client, state, &session, show, solo, sink);
            crate::Submission::Local
        }
        protocol::Operation::SelectSession {
            session,
            gesture,
            visible,
        } => {
            write_selection(client, state, selection, &session, gesture, &visible, sink);
            crate::Submission::Local
        }
        protocol::Operation::JumpToNode { session, index } => {
            client.jump_to(&session, index);
            crate::Submission::Local
        }
        protocol::Operation::MarkNode {
            session,
            index,
            marked,
        } => {
            if let Err(error) = client.set_outline_mark(&session, index, marked, sink) {
                client.answer(LineKind::Error, &format!("could not save: {error}"), sink);
            }
            crate::Submission::Local
        }
        protocol::Operation::ToggleOutline => {
            match state.toggle_outline() {
                Ok(width) => client.answer(
                    LineKind::Result,
                    &format!("render outline_width = {width}"),
                    sink,
                ),
                Err(error) => {
                    client.answer(LineKind::Error, &format!("could not save: {error}"), sink)
                }
            }
            crate::Submission::Local
        }
        operation => client.apply(operation, sink),
    }
}

/// Applies one session-list click through the shared selection model.
///
/// # Invariant
///
/// Plain and toggle are the two clicks `RenderSession` already spells, and they
/// keep that path byte for byte: this function only adds the anchor bookkeeping
/// beside it. Only range takes a new path, one [`State::show_set`] write for the
/// whole span.
fn write_selection(
    client: &mut crate::Client,
    state: &mut State,
    selection: &mut Selection,
    target: &str,
    gesture: SelectGesture,
    visible: &[String],
    sink: &mut dyn Sink,
) {
    match gesture {
        SelectGesture::Plain => {
            selection.note(target, gesture);
            write_session(client, state, target, true, true, sink);
        }
        SelectGesture::Toggle => {
            selection.note(target, gesture);
            let shown = state.is_shown(target);
            write_session(client, state, target, !shown, false, sink);
        }
        SelectGesture::Range => {
            let picked = selection.span(target, visible);
            // The span reads the old anchor first; the note may start a new one
            // when the click had none to span from.
            selection.note(target, gesture);
            write_range(client, state, &picked, target, sink);
        }
    }
}

/// Writes the range's shown set in one save, with the clicked row left sticky.
fn write_range(
    client: &mut crate::Client,
    state: &mut State,
    picked: &[&str],
    target: &str,
    sink: &mut dyn Sink,
) {
    if picked.is_empty() {
        client.answer(
            LineKind::Error,
            "no visible session row was named, so nothing was selected",
            sink,
        );
        return;
    }
    // Only a session the window draws is a window: the list on screen is the
    // one a linkless start kept.
    let listed = client.listed();
    let live: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
    let closed = match state.show_set(picked, |held| live.contains(&held)) {
        Ok(closed) => closed,
        Err(error) => {
            client.answer(LineKind::Error, &format!("could not save: {error}"), sink);
            return;
        }
    };
    // The clicked row carries the input and configuration, as a plain click does.
    if let Err(error) = set_session_sticky(client, state, target) {
        client.answer(LineKind::Error, &format!("could not save: {error}"), sink);
    }
    let others = match closed {
        0 => String::new(),
        closed => format!(", {closed} other session(s) hidden"),
    };
    client.answer(
        LineKind::Result,
        &format!("render {} = true{others}", picked.join(", ")),
        sink,
    );
}

/// Makes a session and every sticky type in its `SessionConfig` current.
///
/// # Invariant
///
/// The published `new_session` schema is the one list of nested sticky kinds. The
/// server's config is copied through that schema, so a new nested type is picked up
/// without a second client-side table, and the whole selection is saved once.
fn set_session_sticky(client: &crate::Client, state: &mut State, name: &str) -> anyhow::Result<()> {
    let mut entries = vec![("session".to_string(), name.to_string())];
    if let Some(row) = client.sessions().iter().find(|row| row.name == name)
        && let Some(spec) = client
            .commands()
            .iter()
            .find(|spec| spec.name == "new_session")
        && let Some(config) = spec.args.iter().find(|arg| arg.name == "config")
        && let Some(schema) = &config.schema
    {
        collect_sticky_entries(schema, &row.config, config.kind.as_deref(), &mut entries);
    }
    state.use_sticky(&entries)
}

/// One value and every nested value whose schema declares a sticky kind.
fn collect_sticky_entries(
    schema: &serde_json::Value,
    value: &serde_json::Value,
    kind: Option<&str>,
    entries: &mut Vec<(String, String)>,
) {
    if let Some(kind) = kind {
        let stated = match value {
            serde_json::Value::Object(_) => value.to_string(),
            leaf => crate::json_command::word(leaf),
        };
        entries.push((kind.to_string(), stated));
    }
    let serde_json::Value::Object(object) = value else {
        return;
    };
    for (name, property) in protocol::argschema::properties(schema)
        .into_iter()
        .flatten()
    {
        if let Some(value) = object.get(name) {
            collect_sticky_entries(
                property,
                value,
                protocol::argschema::kind(property),
                entries,
            );
        }
    }
}

/// Writes one sticky entry, says what it is, and forgets what followed it.
fn write_sticky(
    client: &mut crate::Client,
    state: &mut State,
    kind: &str,
    value: &str,
    sink: &mut dyn Sink,
) {
    match state.change_sticky(kind, value) {
        Ok(changed) => {
            client.answer(LineKind::Result, &format!("sticky {kind} = {value}"), sink);
            if changed {
                forget(client, state, kind, sink);
            }
        }
        Err(e) => client.answer(LineKind::Error, &format!("could not save: {e}"), sink),
    }
}

/// Shows or hides one session's window.
///
/// # Invariant
///
/// It changes a view and never the state: the blocks a session already said are
/// still held, so `true` after `false` brings them back. It also moves the
/// sticky session -- shown makes it sticky, hiding the sticky one clears it --
/// so a click and a typed line leave the same window behind. `solo` closes the
/// other windows in the same write: a selection is one session.
fn write_session(
    client: &mut crate::Client,
    state: &mut State,
    name: &str,
    show: bool,
    solo: bool,
    sink: &mut dyn Sink,
) {
    let written = if show && solo {
        // Only a session the window draws is a window: the list on screen is the
        // one a linkless start kept.
        let listed = client.listed();
        let live: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
        state.show_only(name, |held| live.contains(&held))
    } else {
        state.set_shown(name, show).map(|()| 0)
    };
    let closed = match written {
        Ok(closed) => closed,
        Err(e) => {
            client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
            return;
        }
    };
    let saved = if show {
        set_session_sticky(client, state, name)
    } else if state.sticky().get("session") == Some(name) {
        state.del_sticky("session").map(|_| ())
    } else {
        Ok(())
    };
    if let Err(e) = saved {
        client.answer(LineKind::Error, &format!("could not save: {e}"), sink);
    }
    // One line: what the operator asked for, and what else it closed.
    let others = match closed {
        0 => String::new(),
        closed => format!(", {closed} other session(s) hidden"),
    };
    client.answer(
        LineKind::Result,
        &format!("render {name} = {show}{others}"),
        sink,
    );
}

/// Forgets what followed a sticky entry that just changed, and says so.
///
/// # Invariant
///
/// SPEC's `sticky to xxx` is applied where the entries live: a model's level is
/// not carried to another model, and the reader is told rather than left to
/// notice that a line it never typed stopped applying.
pub fn forget(client: &mut crate::Client, state: &mut State, changed: &str, sink: &mut dyn Sink) {
    let gone = state.forget_followers(changed, &follows(client));
    if gone.is_empty() {
        return;
    }
    // One row: SPEC's row is the last thing told, and a row each would leave one.
    let (what, verb) = if gone.len() == 1 {
        ("sticky entry".to_string(), "it follows")
    } else {
        ("sticky entries".to_string(), "they follow")
    };
    client.answer(
        LineKind::System,
        &format!("{what} {} cleared: {verb} {changed}", gone.join(", ")),
        sink,
    );
}

/// Every published dependency: the entry a value keys on, and the one it follows.
pub fn follows(client: &crate::Client) -> Vec<(String, String)> {
    client
        .commands()
        .iter()
        .flat_map(|command| command.args.iter())
        .filter_map(|arg| {
            let kind = arg.kind.clone()?;
            let parent = arg.sticky_to.clone()?;
            Some((kind, parent))
        })
        .collect()
}

/// The completion a window offers: its own commands, then the server's catalog.
///
/// # Invariant
///
/// One catalog per caller, and the window seeds its own with the commands it
/// runs: the command layer's catalog carries what the server publishes and
/// nothing of this one's, so a one-shot process cannot complete them and cannot
/// be handed one by accident.
pub struct Window {
    own: crate::Catalog,
    server: crate::SharedCompleter,
}

impl Window {
    pub fn new(server: crate::SharedCompleter) -> Self {
        let own = crate::Catalog::new();
        own.set_commands(protocol::client_commands());
        Self { own, server }
    }

    /// Hands the completion to a front-end that reads it.
    pub fn shared(&self) -> crate::SharedCompleter {
        std::sync::Arc::new(Self {
            own: self.own.clone(),
            server: self.server.clone(),
        })
    }

    /// Tells the completion what the window's own state is now.
    pub fn refresh(&self, client: &crate::Client, state: &State) {
        self.own
            .set_sticky(state.sticky().entries(), state.sticky().used());
        self.own.set_message_session(state.sticky().get("session"));
        self.own.set_sessions(client.sessions().to_vec());
        self.own
            .set_roots(state.home(), &std::env::current_dir().unwrap_or_default());
    }
}

impl crate::Completer for Window {
    fn complete(&self, line: &str, cursor: usize) -> crate::Offered {
        match head(line) {
            Some(name) if handles(name) => self.own.complete(line, cursor),
            // The word names both sides: `/set` is `set_session` and `set_render`.
            // See `docs/notes/tui-command.md`.
            _ if line.trim_start().starts_with('/') && in_command_word(line, cursor) => {
                self.both(line, cursor)
            }
            _ => self.server.complete(line, cursor),
        }
    }

    fn wants(&self) -> bool {
        // A client command names no remote, so a listing is never wanted here.
        self.server.wants()
    }
}

impl Window {
    /// Both sides' command words: the ones this window runs and the ones the
    /// server does.
    ///
    /// # Invariant
    ///
    /// Names, not arguments: past its command word a line belongs to one command,
    /// and which one is the head's to say, so no argument is ever completed from
    /// the window's own catalog on a line the server will run.
    fn both(&self, line: &str, cursor: usize) -> crate::Offered {
        let typed = head(line).unwrap_or_default();
        // Two catalogs answer the one word: the trait is what makes `Catalog`
        // callable beside the server's completer.
        let own = crate::Completer::complete(&self.own, line, cursor);
        merged(self.server.complete(line, cursor), own, typed)
    }
}

/// Whether the cursor is still in the line's command word.
///
/// # Invariant
///
/// The word the slash starts, and nothing after the first space: past it the line
/// belongs to one command, whose own catalog answers for it.
fn in_command_word(line: &str, cursor: usize) -> bool {
    let start = line.len() - line.trim_start().len();
    let rest = &line[start..];
    let end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
    cursor.min(line.len()) <= end
}

/// One side's candidates, then the other's, under one rule about order.
///
/// # Invariant
///
/// A prefix match comes first across both lists, not within each: two catalogs
/// sorted apart would read as the server's answers followed by the window's, and
/// the operator would read that as one list in a strange order.
fn merged(mut server: crate::Offered, own: crate::Offered, typed: &str) -> crate::Offered {
    for item in own.items {
        if !server.items.iter().any(|held| held.label == item.label) {
            server.items.push(item);
        }
    }
    server
        .items
        .sort_by_key(|c| !c.label.trim_start_matches('/').starts_with(typed));
    server
}

/// The command word of a line being typed, without its slash.
fn head(line: &str) -> Option<&str> {
    line.trim_start()
        .strip_prefix('/')?
        .split_whitespace()
        .next()
        .filter(|word| !word.is_empty())
}
