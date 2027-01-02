//! The completion source the TUI asks, and nowhere else.
//!
//! See `docs/notes/client-catalog.md`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::complete::{Completer, Item, Offered, Rank, token_bounds};
use crate::json_place::{self, Read};
use crate::leaf::Leaf;
use crate::render_wire::ModelChoice;
use crate::sticky_value::{Entries, Slot};
use crate::used::Used;
use protocol::{Args, CommandSpec, CompletionSource, ModelInfo, Reference, SessionInfo};
use serde_json::Value;

/// A catalog that can be swapped while the TUI holds a reference to it.
#[derive(Clone, Default)]
pub struct Catalog(Arc<RwLock<Inner>>);

struct Inner {
    /// Every command this client knows: the greeting, or what a front-end seeded.
    published: Vec<CommandSpec>,
    /// The live sessions, as the server published them: the names a value
    /// completes against, and where each one works.
    ///
    /// # Invariant
    ///
    /// A value that belongs to a session -- a skill's name, a relative path -- is
    /// read from *that* session's directory, never from this process's: the server
    /// resolves it in the session, and a window launched elsewhere would otherwise
    /// offer a name that cannot be opened.
    sessions: Vec<SessionInfo>,
    /// The session a bare message goes to, as the sticky arguments name it.
    message_session: Option<String>,
    /// The harness home, whose `skills/` is the second root.
    home: PathBuf,
    /// Where a local session starts: the server's own directory, as it published it.
    ///
    /// # Invariant
    ///
    /// The server's, not this process's: a value completed here is resolved there,
    /// and two directories that agree only by luck is what this file keeps apart.
    server_cwd: PathBuf,
    /// What the window remembers for the sticky kinds, as it last said so.
    remembered: Arc<Remembered>,
    /// The models a request could run on here, and what each of them takes.
    models: Vec<ModelInfo>,
    /// The model this server runs a session on when nothing names one.
    default_model: Option<String>,
    /// Directories a remote answered with, keyed by remote and directory, and
    /// when each answer arrived.
    remote_paths: HashMap<String, (Vec<Item>, std::time::Instant)>,
    /// The names a config holds, for reading `--remote` off the line. Taken from
    /// the published catalog rather than kept here.
    remotes: HashSet<String>,
    /// The path each line last asked for and has no answer for.
    ///
    /// # Invariant
    ///
    /// One entry per machine, never one per directory: the line is completed on every
    /// keystroke, so a queue keyed by directory asks for a listing per letter typed,
    /// answers them in order, and is always behind the cursor. The key is the whole
    /// path, so a peer's `/home/a` and this machine's `/home/a` never share an entry.
    wanted: HashMap<String, String>,
    /// The directory each machine is being asked for, keyed by its own prefix.
    inflight: HashMap<String, String>,
    /// Bumped whenever a listing lands, so a front-end repaints the popup.
    listings_version: u64,
    /// The skills each session's roots hold, as the server answered them.
    ///
    /// # Invariant
    ///
    /// Keyed by the session that asked: the walk is its directory's, its machine's
    /// and the home's, so a line that names another session is another answer.
    listed_skills: HashMap<String, (Vec<Item>, std::time::Instant)>,
    /// The sessions the completion has asked about and has no answer for yet.
    wanted_skills: HashSet<String>,
    /// The sessions being asked for right now, so a second question never queues
    /// behind the first.
    inflight_skills: HashSet<String>,
}

/// Where one input line's relative values are read, and how.
#[derive(Clone)]
struct Place {
    /// The directory: the line's session's own, or the one the server runs in.
    dir: PathBuf,
    /// The machine that directory is on, when it is not this one.
    peer: Option<String>,
    /// The session a skill is read from; empty when the line names none.
    session: Option<String>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            published: Vec::new(),
            sessions: Vec::new(),
            message_session: None,
            home: PathBuf::new(),
            server_cwd: std::env::current_dir().unwrap_or_default(),
            remembered: Arc::default(),
            models: Vec::new(),
            default_model: None,
            remote_paths: HashMap::new(),
            remotes: HashSet::new(),
            wanted: HashMap::new(),
            inflight: HashMap::new(),
            listings_version: 0,
            listed_skills: HashMap::new(),
            wanted_skills: HashSet::new(),
            inflight_skills: HashSet::new(),
        }
    }
}

impl Inner {
    /// The command this line names.
    ///
    /// # Invariant
    ///
    /// What was published, and nothing of this layer's own: a command a front-end
    /// runs itself is seeded through [`Catalog::set_commands`] like any other, so
    /// there is one list and one reader.
    fn find(&self, name: &str) -> Option<&CommandSpec> {
        self.published.iter().find(|c| c.name == name)
    }

    /// Every command this client completes.
    fn all(&self) -> Vec<CommandSpec> {
        self.published.clone()
    }
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }
    /// Replaces the catalog with the one the greeting carried.
    pub fn set_commands(&self, commands: Vec<CommandSpec>) {
        self.write().published = commands;
    }

    /// The machines the server configures, as the greeting published them.
    ///
    /// # Invariant
    ///
    /// The server's list, not one inferred here: no command declares a machine as an
    /// argument any more -- a path names it -- so reading the set off the catalog left
    /// it empty, and a `remote://` value could offer no machine but the local one.
    /// See `docs/notes/client-catalog.md`.
    pub fn set_remotes(&self, names: Vec<String>) {
        self.write().remotes = names.into_iter().collect();
    }

    pub fn set_sessions(&self, sessions: Vec<SessionInfo>) {
        self.write().sessions = sessions;
    }

    /// The session a bare message goes to, as the sticky arguments name it.
    pub fn set_message_session(&self, name: Option<&str>) {
        self.write().message_session = name.map(str::to_string);
    }

    /// The home whose `skills/` is read, and the directory the server itself runs in.
    pub fn set_roots(&self, home: &Path, server_cwd: &Path) {
        let mut inner = self.write();
        inner.home = home.to_path_buf();
        if !server_cwd.as_os_str().is_empty() {
            inner.server_cwd = server_cwd.to_path_buf();
        }
    }

    /// The listings a completion wants, as whole paths; taking them is what stops a
    /// repeat ask.
    pub fn take_wanted(&self) -> Vec<String> {
        let mut inner = self.write();
        let asked = std::mem::take(&mut inner.wanted);
        let mut sending = Vec::new();
        for (path, directory) in asked {
            let machine = machine_of(&path);
            // Already asked: what is missing is the answer, not the question.
            if inner.inflight.get(&machine) == Some(&directory) {
                continue;
            }
            inner.inflight.insert(machine, directory);
            sending.push(path);
        }
        sending
    }

    /// Records what a path's machine answered, so the next completion offers it.
    ///
    /// # Invariant
    ///
    /// `path` keys the question; `read` is the directory read, where candidates stand.
    /// They differ only for a machine and no directory: that machine answers with its
    /// own starting directory, the only one that can spell it. A directory is two
    /// candidates -- its complete path, then its trailing `/`; a file is one. See
    /// `docs/notes/client-catalog.md`.
    pub fn fill_paths(&self, path: &str, read: &str, entries: Vec<(String, bool)>) {
        let (typed, machine) = match typed_of(path) {
            Some(pair) => pair,
            None => return,
        };
        // The candidates stand in the directory the answer says it read: only the
        // machine can spell where it starts.
        let answered = read.to_string();
        let read = match typed_of(&answered) {
            Some((tail, _)) => tail,
            None => return,
        };
        // The directory keeps its separator: joining a name must not double it.
        let at = read.trim_end_matches('/');
        let named: Vec<Item> = entries
            .into_iter()
            .flat_map(|(name, is_dir)| {
                if is_dir {
                    vec![
                        Item::path(format!("{at}/{name}"), "dir"),
                        Item::path(format!("{at}/{name}/"), "dir"),
                    ]
                } else {
                    vec![Item::word(format!("{at}/{name}"), "file")]
                }
            })
            .collect();
        let mut inner = self.write();
        // This machine may be asked again, and the line says what it now wants.
        if inner.inflight.get(&machine).map(String::as_str) == Some(typed.as_str()) {
            inner.inflight.remove(&machine);
        }
        // Filed here under the path asked, the next keystroke's key; an empty tail holds
        // the machine's starting directory alone.
        let held = match typed.is_empty() {
            true => vec![Item::path(read.clone(), "start").ranked(Rank::Special)],
            false => named.clone(),
        };
        let asked_at = std::time::Instant::now();
        inner
            .remote_paths
            .insert(path.to_string(), (held, asked_at));
        if !typed.is_empty() {
            // The same listing answers the answered path, so its own keystrokes hit it.
            inner.remote_paths.insert(answered, (named, asked_at));
        }
        inner.listings_version += 1;
    }

    /// Records that a path's machine did not answer one listing.
    ///
    /// # Invariant
    ///
    /// The question is no longer in flight: a refused or unanswered listing must
    /// not be remembered as one still being answered, or the same directory is
    /// never asked for again and its popup stays empty for good.
    pub fn fail_paths(&self, path: &str) {
        self.write().inflight.remove(&machine_of(path));
    }

    /// How many listings have arrived; a front-end repaints when this changes.
    pub fn listings_version(&self) -> u64 {
        self.read().listings_version
    }

    /// The sessions the completion asked the server about and has no answer for.
    ///
    /// # Invariant
    ///
    /// A question already in flight is not asked again: the line is completed on
    /// every keystroke, so a queue that re-asked would be behind the cursor.
    pub fn take_wanted_skills(&self) -> Vec<String> {
        let mut inner = self.write();
        let asked: Vec<String> = inner.wanted_skills.drain().collect();
        let mut sending = Vec::new();
        for session in asked {
            if !inner.inflight_skills.insert(session.clone()) {
                continue;
            }
            sending.push(session);
        }
        sending
    }

    /// Records the skills a session's roots hold, as the server answered them.
    ///
    /// # Invariant
    ///
    /// A skill's path is its row's `detail`: the popup says where the name stands,
    /// and that path is the one `@skill(...)` writes into the row it expands.
    pub fn fill_skills(&self, session: &str, skills: Vec<(String, String)>) {
        let items: Vec<Item> = skills
            .into_iter()
            .map(|(name, path)| Item::word(name, path))
            .collect();
        let mut inner = self.write();
        inner.inflight_skills.remove(session);
        inner
            .listed_skills
            .insert(session.to_string(), (items, std::time::Instant::now()));
        inner.listings_version += 1;
    }

    /// Records that the server did not answer one session's skills.
    ///
    /// # Invariant
    ///
    /// The question is no longer in flight, for the reason [`Catalog::fail_paths`]
    /// states: a question remembered as still being answered is never asked again.
    pub fn fail_skills(&self, session: &str) {
        self.write().inflight_skills.remove(session);
    }

    /// Everything a completion reads, for a line whose words are already split.
    fn snapshot(&self, words: &[String]) -> Snapshot {
        let (all, sessions, remembered, models, default_model, message_session) = {
            let inner = self.read();
            (
                inner.all(),
                inner.sessions.clone(),
                Arc::clone(&inner.remembered),
                inner.models.clone(),
                inner.default_model.clone(),
                inner.message_session.clone(),
            )
        };
        Snapshot {
            all,
            sessions,
            remembered,
            models,
            default_model,
            message_session,
            place: self.place(words),
        }
    }

    /// The arguments of this line whose value nothing would accept.
    ///
    /// # Invariant
    ///
    /// Only an argument that publishes `accepts` can be refused here: every other
    /// source says what is worth offering rather than what is allowed, and calling
    /// a suggestion a requirement is what the `accepts` field exists to stop.
    /// See `docs/notes/cli-catalog.md`.
    pub fn refused_values(&self, line: &str, args: &Args) -> Vec<(String, String)> {
        let words: Vec<String> = words_of_line(line);
        let snapshot = self.snapshot(&words);
        let ctx = snapshot.ctx(self);
        let Some(spec) = words
            .first()
            .map(|c| c.trim_start_matches('/'))
            .and_then(|c| command_named(&ctx.all, c))
        else {
            return Vec::new();
        };
        let model = model_named(&ctx, &words);
        let mut refused = Vec::new();
        for arg in &spec.args {
            let Some(value) = args.get(&arg.name) else {
                continue;
            };
            if let Some(accepts) = &arg.accepts {
                let word = crate::json_command::word(value);
                if accepts.takes(model.as_deref(), &word) == Some(false) {
                    refused.push((arg.name.clone(), word));
                }
            }
            if let Some(schema) = &arg.schema {
                Self::refused_struct(
                    schema,
                    schema,
                    value,
                    &arg.name,
                    model.as_deref(),
                    &mut refused,
                );
            }
        }
        refused
    }

    /// The leaves of one structured value its model would refuse, named by path.
    fn refused_struct(
        root: &Value,
        schema: &Value,
        value: &Value,
        path: &str,
        model: Option<&str>,
        refused: &mut Vec<(String, String)>,
    ) {
        let Some(object) = value.as_object() else {
            return;
        };
        let schema = protocol::argschema::deref(root, schema);
        for (name, property) in protocol::argschema::properties(schema)
            .into_iter()
            .flatten()
        {
            let Some(value) = object.get(name) else {
                continue;
            };
            let property = protocol::argschema::deref(root, property);
            let path = format!("{path}.{name}");
            if protocol::argschema::is_struct(property) {
                Self::refused_struct(root, property, value, &path, model, refused);
                continue;
            }
            let Some(accepts) = protocol::argschema::accepts(property) else {
                continue;
            };
            let word = crate::json_command::word(value);
            if accepts.takes(model, &word) == Some(false) {
                refused.push((path, word));
            }
        }
    }

    /// What the window remembers: the sticky entries in force, and the values each
    /// kind was used with before them.
    pub fn set_sticky(&self, entries: &Entries, used: Arc<Used>) {
        self.write().remembered = Arc::new(Remembered {
            entries: entries.clone(),
            used,
        });
    }

    /// The models a request could run on here, as the greeting published them.
    pub fn set_models(&self, models: Vec<ModelInfo>) {
        self.write().models = models;
    }

    /// The model this server falls back to, for a line that names none and
    /// belongs to no session yet.
    pub fn set_default_model(&self, model: &str) {
        self.write().default_model = Some(model.to_string());
    }

    /// The model a session gets when its creation names none.
    pub fn default_model(&self) -> Option<String> {
        self.read().default_model.clone()
    }

    /// Every model the roster names, with the thinking levels the published
    /// `new_session` schema says that model takes.
    ///
    /// # Invariant
    ///
    /// Two published lists and no walk of this process's own: the roster's models,
    /// and the `config.model_config.thinking` levels of the `new_session` argument
    /// schema. A model the schema names no level for is offered with an empty list,
    /// which is the roster's own "no opinion" and never "takes none". See
    /// `docs/notes/client-catalog.md`.
    pub fn model_choices(&self) -> Vec<ModelChoice> {
        let levels = self.thinking_levels();
        self.read()
            .models
            .iter()
            .map(|row| ModelChoice {
                model: row.model.clone(),
                thinking: levels.get(&row.model).cloned().unwrap_or_default(),
            })
            .collect()
    }

    /// The directories a new session can be placed in, in the order a form draws them.
    ///
    /// # Invariant
    ///
    /// Spelled as `new_session`'s `config.workspace.cwd` takes one: the server's own
    /// directory first, then each session's published `config.workspace.cwd`, then each
    /// configured machine's own starting directory, each once. A session's directory is
    /// never respelled here: a peer's arrives with its `remote://<name>/` prefix.
    /// See `docs/notes/client-catalog.md`.
    pub fn cwd_choices(&self) -> Vec<String> {
        let inner = self.read();
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut add = |cwd: &str| {
            if !cwd.is_empty() && seen.insert(cwd.to_string()) {
                out.push(cwd.to_string());
            }
        };
        add(&inner.server_cwd.to_string_lossy());
        for session in &inner.sessions {
            add(session_stated_cwd(session));
        }
        let mut machines: Vec<&String> = inner.remotes.iter().collect();
        machines.sort();
        for name in machines {
            add(&format!("{}{name}/", protocol::meta_prefix()));
        }
        out
    }

    /// What each model takes as a thinking level, from the `new_session` schema.
    fn thinking_levels(&self) -> BTreeMap<String, Vec<String>> {
        let inner = self.read();
        let Some(spec) = inner.find("new_session") else {
            return BTreeMap::new();
        };
        let Some(schema) = spec
            .args
            .iter()
            .find(|argument| argument.name == "config")
            .and_then(|argument| argument.schema.as_ref())
        else {
            return BTreeMap::new();
        };
        let Some(thinking) = protocol::argschema::properties(schema)
            .and_then(|properties| properties.get("model_config"))
            .and_then(|model_config| {
                protocol::argschema::properties(protocol::argschema::deref(schema, model_config))
            })
            .and_then(|properties| properties.get("thinking"))
        else {
            return BTreeMap::new();
        };
        match protocol::argschema::accepts(thinking) {
            Some(protocol::Accepts::PerModel(table)) => table,
            _ => BTreeMap::new(),
        }
    }

    /// Where one input line's values are read, and which machine they are on.
    ///
    /// # Invariant
    ///
    /// Two answers, in this order: a `cwd`/`path` on the line that names a machine with
    /// its `remote://` prefix, then the machine the line's session records. There is no
    /// third: a path is the only thing that says which machine, so no flag competes with
    /// it. The directory is the session's own when the line has one, and the server's
    /// otherwise. See `docs/notes/cli-catalog.md`.
    fn place(&self, words: &[String]) -> Place {
        let inner = self.read();
        let session = session_on_line(
            &inner.published,
            inner.message_session.as_deref(),
            &inner.sessions,
            words,
        );
        let peer = named_machine(words).or_else(|| session.and_then(|s| s.remote.clone()));
        let dir = session
            .map(|s| PathBuf::from(&s.cwd))
            // A session on a peer records its directory in that machine's spelling.
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| inner.server_cwd.clone());
        Place {
            dir,
            peer,
            session: session.map(|s| s.name.clone()),
        }
    }

    /// The skills a line can open, as the server last answered for its session.
    ///
    /// # Invariant
    ///
    /// One walk for the whole harness: the server resolves these with the same
    /// `installed_for` that a skill call and `@skill(...)` read, and this layer only
    /// remembers an answer and asks for a new one -- it never walks a directory of
    /// its own, because the content's tree is a path the client does not own. See
    /// `docs/notes/client-commands.md`.
    fn skills(&self, place: &Place) -> Vec<Item> {
        let session = place.session.clone().unwrap_or_default();
        let cached = self.read().listed_skills.get(&session).cloned();
        if cached
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= REVALIDATE)
        {
            self.write().wanted_skills.insert(session);
        }
        cached.map(|(items, _)| items).unwrap_or_default()
    }

    pub fn commands(&self) -> Vec<CommandSpec> {
        self.read().all()
    }

    pub fn command(&self, name: &str) -> Option<CommandSpec> {
        self.read().find(name).cloned()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.0.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.0.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// The sticky entries in force and the values used before them, as the window
/// last stated them.
#[derive(Default)]
struct Remembered {
    entries: Entries,
    used: Arc<Used>,
}

/// What a value may be completed against, snapshotted so no lock is held --
/// except the listing cache.
struct Ctx<'a> {
    sessions: &'a [SessionInfo],
    /// What the window remembers for the sticky kinds.
    remembered: &'a Remembered,
    /// The models a request could run on here, and the server's own default.
    models: &'a [ModelInfo],
    default_model: Option<&'a str>,
    /// The session a bare message goes to, which a value completes against when
    /// the line names none.
    message_session: Option<&'a str>,
    /// Where this line reads: its session's directory, and that machine.
    place: Place,
    all: &'a [CommandSpec],
    catalog: &'a Catalog,
}

/// Every source a completion reads, taken under the lock and held together.
struct Snapshot {
    all: Vec<CommandSpec>,
    sessions: Vec<SessionInfo>,
    remembered: Arc<Remembered>,
    models: Vec<ModelInfo>,
    default_model: Option<String>,
    message_session: Option<String>,
    place: Place,
}

impl Snapshot {
    fn ctx<'a>(&'a self, catalog: &'a Catalog) -> Ctx<'a> {
        Ctx {
            sessions: &self.sessions,
            remembered: &self.remembered,
            models: &self.models,
            default_model: self.default_model.as_deref(),
            message_session: self.message_session.as_deref(),
            place: self.place.clone(),
            all: &self.all,
            catalog,
        }
    }
}

impl Completer for Catalog {
    fn wants(&self) -> bool {
        let inner = self.read();
        !inner.wanted.is_empty() || !inner.wanted_skills.is_empty()
    }

    fn complete(&self, line: &str, cursor: usize) -> Offered {
        let (_, _, token) = token_bounds(line, cursor);
        // `/` starts a command; a message completes only its `@` references.
        let brief = !line.trim_start().starts_with('/');
        // A message is prose, and `--session` inside prose is a word of it.
        let words: Vec<String> = if brief {
            Vec::new()
        } else {
            words_of_line(line)
        };
        let snapshot = self.snapshot(&words);
        let ctx = snapshot.ctx(self);
        if brief {
            return reference(&ctx, line, cursor, &token);
        }
        json_complete(&ctx, line, cursor, &words)
    }
}

/// Completes a message's `@multimodal(...)`, `@skill(...)`, `@file(...)` and
/// `@session(...)` references.
///
/// # Invariant
///
/// Two steps that never overlap for `@file`/`@skill`/`@session`: the prefix, then
/// the value. `@multimodal` opens paired parentheses and then completes its members
/// (`<path>` first, `fps = <float>` after a comma) the way a command's JSON object
/// completes (`multimodal_group`). See `docs/notes/client-catalog.md`.
fn reference(ctx: &Ctx, line: &str, cursor: usize, token: &str) -> Offered {
    if let Some(offered) = multimodal_group(ctx, line, cursor) {
        return offered;
    }
    let (start, token_end, _) = token_bounds(line, cursor);
    if let Some((at, kind, typed)) = opening(token) {
        if kind == Reference::Multimodal {
            // Cursor stands past the group's `)`, where nothing of the group is typed.
            return Offered::default();
        }
        // `@file(pa`: the value is what gets replaced, from just past the `(`.
        return Offered {
            start: Some(start + at + kind.prefix().len()),
            items: closed(value(kind, typed, ctx)),
            ..Offered::default()
        };
    }
    // `@file( pa`: the value is its own word. A prefix that already carries one is
    // not: that word is prose.
    let previous = line[..start.min(line.len())].split_whitespace().next_back();
    if let Some((_, kind, "")) = previous.and_then(opening) {
        return Offered {
            items: closed(value(kind, token, ctx)),
            ..Offered::default()
        };
    }
    // `@`, `@fi`, `看下@fi`: the three prefixes themselves, and nothing else.
    let Some(at) = token.rfind('@') else {
        return Offered::default();
    };
    let bare = &token[at + 1..];
    Offered {
        start: Some(start + at),
        items: Reference::ALL
            .into_iter()
            .filter(|kind| kind.name().contains(bare))
            .map(|kind| match kind {
                Reference::Multimodal => multimodal_prefix((start + at, token_end)),
                other => prefix_candidate(other),
            })
            .collect(),
        ..Offered::default()
    }
}

/// What a reference is for, said in the popup's right-hand column.
fn reference_detail(kind: Reference) -> &'static str {
    match kind {
        Reference::Multimodal => "attach image, video or audio",
        Reference::Skill => "fetch a skill's metadata",
        Reference::File => "mention a file",
        Reference::Session => "mention a session",
    }
}

/// The prefix as a candidate: `@file(`, and no space after it, because the value
/// stands inside the group it opens.
fn prefix_candidate(kind: Reference) -> Item {
    Item::path(kind.prefix(), reference_detail(kind))
}

/// `@multimodal($0)` paired, caret inside -- a command's `{...}` counterpart.
fn multimodal_prefix(range: (usize, usize)) -> Item {
    Item::at(
        range,
        format!("{}$0)", Reference::Multimodal.prefix()),
        true,
        Reference::Multimodal.prefix(),
        reference_detail(Reference::Multimodal),
    )
}

/// Where the caret stands inside a partly typed `@multimodal(...)` group.
struct MultimodalPlace {
    /// Member index separated by top-level commas: `0` is `<path>`, `1` is `fps`.
    segment: usize,
    /// Byte range in `line` the candidate replaces (including a member's comma for values).
    range: (usize, usize),
    /// What has been typed of the value or key fragment, unquoted where a path.
    fragment: String,
    /// Whether the range swallowed the `,` that ended its member.
    comma: bool,
    /// `true` when the caret names a keyword (`fps`), `false` when it fills a value.
    typing_key: bool,
    /// In value position, whether the `=` that opened the value belongs to `fps`.
    key_fps: bool,
    /// Keyword field names already stated in earlier members of this group.
    stated: Vec<String>,
}

/// Completes inside an open `@multimodal(` group containing `cursor`, if any.
///
/// # Invariant
///
/// The group's `)` stays the operator's: no candidate here writes or swallows it.
/// Member 0 is `<path>`; after a comma `fps` is offered unless an earlier member
/// already stated it, and `fps`'s value offers MiniMax's sampling rates. Same token,
/// comma and subject rules as `object_completion`. See `docs/notes/client-catalog.md`.
fn multimodal_group(ctx: &Ctx, line: &str, cursor: usize) -> Option<Offered> {
    let mut cursor = cursor.min(line.len());
    while !line.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let (open, inner_end) = multimodal_interior(line, cursor)?;
    let place = multimodal_place(line, open, inner_end, cursor);
    let range = place.range;
    if place.segment == 0 {
        return Some(multimodal_path_offered(
            ctx,
            &place.fragment,
            range,
            place.comma,
        ));
    }
    if place.typing_key {
        let already = place.stated.iter().any(|key| key == "fps");
        let matched = "fps".contains(&place.fragment.to_ascii_lowercase());
        let items = match !already && matched {
            true => vec![Item::at(
                range,
                "fps = $0",
                true,
                "fps =",
                "video sampling fps (0.2–5, default 2)",
            )],
            false => Vec::new(),
        };
        return Some(Offered {
            subject: Some("multimodal".to_string()),
            start: Some(range.0),
            end: Some(range.1),
            items,
        });
    }
    if !place.key_fps || place.stated.iter().any(|key| key == "fps") {
        return Some(Offered {
            subject: Some("multimodal.fps".to_string()),
            start: Some(range.0),
            end: Some(range.1),
            items: Vec::new(),
        });
    }
    let rates = [
        ("0.2", "MiniMax fps (0.2–5)"),
        ("0.5", "MiniMax fps (0.2–5)"),
        ("1", "MiniMax fps (0.2–5)"),
        ("2", "default · MiniMax fps (0.2–5)"),
        ("5", "MiniMax fps (0.2–5)"),
    ];
    let listed: Vec<Item> = rates
        .into_iter()
        .map(|(label, detail)| Item::word(label, detail))
        .collect();
    let items = narrowed(&listed, &place.fragment)
        .into_iter()
        .map(|item| {
            let whole = match place.comma {
                true => format!("{},$0", item.label),
                false => format!("{}$0", item.label),
            };
            Item::at(range, whole, true, item.label, item.detail)
        })
        .collect();
    Some(Offered {
        subject: Some("multimodal.fps".to_string()),
        start: Some(range.0),
        end: Some(range.1),
        items,
    })
}

/// The innermost open `@multimodal(` group containing `cursor`: its interior byte bounds.
///
/// # Invariant
///
/// Bounds follow `protocol::reference::group` (quotes and nested parentheses count).
/// A group closed after `cursor` ends at its own `)`; an unclosed one ends at the next
/// newline or the line's end, so prose on the next line is never read as a member.
fn multimodal_interior(line: &str, cursor: usize) -> Option<(usize, usize)> {
    let prefix = Reference::Multimodal.prefix();
    let mut found = None;
    let mut search = 0usize;
    while let Some(relative) = line.get(search..)?.find(prefix) {
        let start = search + relative;
        let open = start + prefix.len();
        if open > cursor {
            break;
        }
        let closed_end = match protocol::reference::group(line, open) {
            Some((inner, _)) => open + inner.len(),
            None => line.len(),
        };
        let inner_end = line[open..closed_end.min(line.len())]
            .find('\n')
            .map(|at| open + at)
            .unwrap_or(closed_end);
        if cursor >= open && cursor <= inner_end {
            found = Some((open, inner_end));
        }
        search = open;
    }
    found
}

/// The member and token span the caret stands on inside `[open, inner_end)`.
///
/// # Invariant
///
/// Only text before `cursor` decides which member the caret is in; a comma inside
/// quotes or nested parentheses never splits members. Ranges never pass `inner_end`
/// (`)` stays untouched), and a value alone takes its trailing `,` into its range.
fn multimodal_place(line: &str, open: usize, inner_end: usize, cursor: usize) -> MultimodalPlace {
    let interior = &line[open..inner_end];
    let at = cursor.saturating_sub(open).min(interior.len());
    let commas = top_level_comma_offsets(interior);
    let before: Vec<usize> = commas
        .iter()
        .copied()
        .filter(|offset| *offset < at)
        .collect();
    let segment = before.len();
    let seg_from = before.last().map(|offset| offset + 1).unwrap_or(0);
    let seg_to = commas
        .iter()
        .copied()
        .find(|offset| *offset >= seg_from)
        .unwrap_or(interior.len());
    let seg = &interior[seg_from..seg_to];
    let leading = seg.len() - seg.trim_start().len();
    let tok_start = seg_from + leading;
    let tok_end = (seg_from + seg.trim_end().len()).max(tok_start);
    let mut stated: Vec<String> = Vec::new();
    for index in 1..segment {
        let from = commas[index - 1] + 1;
        let to = commas[index];
        if let Some((key, _)) = interior[from..to].split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                stated.push(key.to_string());
            }
        }
    }

    let mut comma = false;
    let (start_rel, end_rel, fragment, typing_key, key_fps) = if segment == 0 {
        let partial = &interior[tok_start.min(at)..at];
        let stripped = partial
            .trim()
            .strip_prefix(['"', '\'', '`'])
            .unwrap_or(partial.trim());
        let unquoted = stripped.strip_suffix(['"', '\'', '`']).unwrap_or(stripped);
        let end = tok_end.max(at).min(seg_to);
        (tok_start.min(at), end, unquoted.to_string(), false, false)
    } else {
        let head = &interior[seg_from..at.min(seg_to)];
        if let Some(eq_in_head) = head.find('=') {
            let eq = seg_from + eq_in_head;
            let key = interior[seg_from..eq].trim();
            let val_slice = &interior[eq + 1..seg_to];
            let val_lead = val_slice.len() - val_slice.trim_start().len();
            let val_start = eq + 1 + val_lead;
            let val_end = (eq + 1 + val_slice.trim_end().len()).max(val_start);
            if at < val_start {
                (at, at, String::new(), false, key == "fps")
            } else {
                let end = val_end.max(at).min(seg_to);
                (
                    val_start,
                    end,
                    interior[val_start..at.min(end)].to_string(),
                    false,
                    key == "fps",
                )
            }
        } else {
            let key_end = match seg.find('=') {
                Some(eq) => {
                    let mut end = seg_from + eq;
                    while end > tok_start && interior.as_bytes()[end - 1].is_ascii_whitespace() {
                        end -= 1;
                    }
                    end
                }
                None => tok_end,
            };
            let start = if at <= key_end { tok_start.min(at) } else { at };
            let end = if at <= key_end {
                key_end.max(start)
            } else {
                at
            };
            let fragment = interior[start..at.min(end).max(start)].to_string();
            (start, end, fragment, true, false)
        }
    };
    let mut end_rel = end_rel;
    if !typing_key && interior.as_bytes().get(end_rel) == Some(&b',') {
        end_rel += 1;
        comma = true;
    }
    MultimodalPlace {
        segment,
        range: (open + start_rel, open + end_rel),
        fragment,
        comma,
        typing_key,
        key_fps,
        stated,
    }
}

/// Offsets of commas outside quotes and nested parentheses in `text`.
fn top_level_comma_offsets(text: &str) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (at, c) in text.char_indices() {
        if let Some(opened) = quote {
            if c == opened {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => offsets.push(at),
            _ => {}
        }
    }
    offsets
}

fn multimodal_path_offered(
    ctx: &Ctx,
    fragment: &str,
    range: (usize, usize),
    comma: bool,
) -> Offered {
    let mut candidates: Vec<(String, String, Rank)> = Vec::new();
    if !fragment.is_empty() {
        candidates.push((fragment.to_string(), "path".to_string(), Rank::Special));
    }
    for item in path_value(ctx, fragment) {
        let rank = item.rank;
        candidates.push((item.label, item.detail, rank));
    }
    candidates.sort_by_key(|(_, _, rank)| *rank);
    let items = candidates
        .into_iter()
        .map(|(path, detail, rank)| {
            let token = multimodal_path_token(&path);
            let whole = match comma {
                true => format!("{token},$0"),
                false => format!("{token}$0"),
            };
            let mut item = Item::at(range, whole, true, path, detail).ranked(rank);
            item.path = false;
            item
        })
        .collect();
    Offered {
        subject: Some("multimodal.path".to_string()),
        start: Some(range.0),
        end: Some(range.1),
        items,
    }
}

/// One path member's spelling: bare, or `"..."` when a comma or outer space needs it.
fn multimodal_path_token(path: &str) -> String {
    let needs_quotes = path.contains(',')
        || path.starts_with(char::is_whitespace)
        || path.ends_with(char::is_whitespace);
    match needs_quotes {
        true => format!("\"{path}\""),
        false => path.to_string(),
    }
}

/// Candidates that close the group they are written in.
///
/// # Invariant
///
/// A value is inserted as `path)`, because a group the operator has to close by hand
/// is a reference the parser reads as prose until they do. A directory keeps its `/`
/// and its open group: Tab on it descends, so the `)` comes when a name is chosen.
fn closed(items: Vec<Item>) -> Vec<Item> {
    items
        .into_iter()
        .map(|item| match item.label.ends_with('/') {
            true => item,
            false => Item::word(format!("{})", item.label), item.detail.clone()),
        })
        .collect()
}

/// The reference `word` carries: its `@`'s offset, kind, and value so far.
fn opening(word: &str) -> Option<(usize, Reference, &str)> {
    let at = word.rfind('@')?;
    let rest = &word[at..];
    let kind = Reference::of_prefix(rest)?;
    Some((at, kind, &rest[kind.prefix().len()..]))
}

/// Completes one reference's value.
///
/// # Invariant
///
/// One group, so one value, and the machine is part of it: `@file(remote://` lists the
/// peers this server knows and `@file(remote://p/` lists that peer's directory. A value
/// already carrying a prefix is completed on the prefix's own machine, exactly as a bare
/// path is completed on the one the line's session stands on.
fn value(kind: Reference, typed: &str, ctx: &Ctx) -> Vec<Item> {
    match kind {
        Reference::Skill => narrowed(&ctx.catalog.skills(&ctx.place), typed),
        Reference::Multimodal | Reference::File => path_value(ctx, typed),
        Reference::Session => session_paths(ctx.sessions, typed),
    }
}

/// Completes a path on the machine the token itself names.
///
/// # Invariant
///
/// A path is the only thing that names a machine (SPEC), so a token carrying a
/// `remote://` prefix is completed on that machine and keeps the prefix in what it
/// writes -- in `@file(...)` and as an argument's value alike. A token that names none
/// is completed on the line's session, the prefix offered beside it.
fn path_value(ctx: &Ctx, token: &str) -> Vec<Item> {
    if let Some(rest) = token.strip_prefix(protocol::meta_prefix()) {
        return remote_value(rest, ctx);
    }
    let mut items = match &ctx.place.peer {
        Some(remote) => remote_paths(ctx, remote, token),
        None => paths(&ctx.place.dir, token),
    };
    // Another machine is nameable beside a path that needs none. No space follows it:
    // the name and the path are one token.
    let prefix = protocol::meta_prefix();
    if prefix.starts_with(token) && token != prefix {
        items.insert(
            0,
            Item::path(prefix.to_string(), "another machine's".to_string()).ranked(Rank::Special),
        );
    }
    items
}

/// The value after `remote://`: a machine's name, then that machine's directory.
///
/// # Invariant
///
/// The names are the ones the catalog publishes plus `local`, this machine stated: a path
/// that must say which machine it is on can name this one rather than staying silent.
fn remote_value(rest: &str, ctx: &Ctx) -> Vec<Item> {
    let prefix = protocol::meta_prefix();
    let Some((name, path)) = rest.split_once('/') else {
        let mut names: Vec<String> = {
            let catalog = ctx.catalog.read();
            catalog.remotes.iter().cloned().collect()
        };
        names.push(protocol::local_machine().to_string());
        names.sort();
        names.dedup();
        return names
            .iter()
            .filter(|remote| remote.starts_with(rest))
            .map(|remote| Item::path(format!("{prefix}{remote}/"), "machine".to_string()))
            .collect();
    };
    remote_paths(ctx, name, path)
        .into_iter()
        .map(|item| {
            let mut item = item;
            let label = item.label.clone();
            item.label = format!("{prefix}{name}/{label}");
            item
        })
        .collect()
}

/// One value's completion, from what the catalog publishes about it.
///
/// # Invariant
///
/// An argument and a field of a structured value answer the one question, so
/// they read one list: the model is a parameter because the caller knows which
/// one the value belongs to, and a field's model is the one the object being
/// typed names. See `docs/notes/client-complete.md`.
fn published(
    completions: &CompletionSource,
    accepts: Option<&protocol::Accepts>,
    label: &str,
    token: &str,
    ctx: &Ctx,
    words: &[String],
    model: Option<&str>,
    named: Option<&str>,
    depth: u8,
) -> Vec<Item> {
    if let Some(accepts) = accepts {
        let values = accepted_values(accepts, model);
        return pick(values.iter().map(String::as_str), token, label);
    }
    match completions {
        CompletionSource::None => Vec::new(),
        CompletionSource::Sessions => session_paths(&ctx.sessions, token),
        CompletionSource::Static(values) => pick(values.iter().map(String::as_str), token, "value"),
        CompletionSource::Arguments => {
            // The types the catalog declares: the only sticky entries there are.
            let kinds = crate::commands::sticky_kinds(ctx.all);
            pick(kinds.iter().map(String::as_str), token, "type")
        }
        // The token decides first: a `remote://` prefix in it names the machine to list.
        CompletionSource::Paths => path_value(ctx, token),
        CompletionSource::StickyArguments => pick(
            ctx.remembered.entries.keys().map(String::as_str),
            token,
            "argument",
        ),
        CompletionSource::Models => pick(
            ctx.models.iter().map(|model| model.model.as_str()),
            token,
            "model",
        ),
        // The machines this server knows, as the catalog's own `--remote` lists them.
        CompletionSource::Remotes => {
            let catalog = ctx.catalog.read();
            pick(catalog.remotes.iter().map(String::as_str), token, "remote")
        }
        CompletionSource::Skills => narrowed(&ctx.catalog.skills(&ctx.place), token),
        // The type the line names; its value completes like that
        // type's argument. See `docs/notes/cli-catalog.md`.
        CompletionSource::OfNamedArgument if depth < 2 => {
            // The required spelling of a name is its remote: that is what a
            // mirrored value completes against.
            match named.and_then(|named| shaped(ctx, named)) {
                Some(arg) => published(
                    &arg.completions,
                    arg.accepts.as_ref(),
                    arg.value_hint.as_deref().unwrap_or("value"),
                    token,
                    ctx,
                    words,
                    model,
                    None,
                    depth + 1,
                ),
                None => Vec::new(),
            }
        }
        CompletionSource::OfNamedArgument => Vec::new(),
    }
}

/// The type a `OfNamedArgument` value mirrors.
///
/// # Invariant
///
/// It is the catalog's first argument, the one a bare word binds, read off the
/// object being typed: a value still being typed leaves the line unreadable as a
/// whole, and the members already finished are what it states.
fn leading_sibling(ctx: &Ctx<'_>, words: &[String], place: &json_place::Place) -> Option<String> {
    let spec = words
        .first()
        .map(|c| c.trim_start_matches('/'))
        .and_then(|c| command_named(&ctx.all, c))?;
    let leading = spec.args.first()?;
    let (_, read) = place
        .levels
        .first()?
        .iter()
        .find(|(name, _)| *name == leading.name)?;
    match read {
        Read::Text(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// The argument whose kind is `named`: the list a free-form value mirrors.
fn shaped<'a>(ctx: &Ctx<'a>, named: &str) -> Option<&'a protocol::ArgSpec> {
    let shaped: Vec<&protocol::ArgSpec> = ctx
        .all
        .iter()
        .flat_map(|c| c.args.iter())
        .filter(|a| {
            a.kind.as_deref() == Some(named)
                && (a.accepts.is_some()
                    || !matches!(
                        a.completions,
                        CompletionSource::None | CompletionSource::OfNamedArgument
                    ))
        })
        .collect();
    shaped
        .iter()
        .find(|a| a.required)
        .or_else(|| shaped.first())
        .copied()
}

/// How long an answer stands before the same directory is asked for again.
///
/// # Invariant
///
/// Above zero, because a repaint re-asks: an answer that were always stale would
/// turn every refresh into another peer round-trip, and the refresh into a loop.
const REVALIDATE: std::time::Duration = std::time::Duration::from_secs(1);

/// The session this line acts on: the one it names, else the one a bare
/// message goes to. See `docs/notes/cli-catalog.md`.
fn session_on_line<'a>(
    all: &[CommandSpec],
    message_session: Option<&str>,
    sessions: &'a [SessionInfo],
    words: &[String],
) -> Option<&'a SessionInfo> {
    let name = session_named(all, message_session, words)?;
    sessions.iter().find(|s| s.name == name)
}

/// The session a line acts on: the value of its kind-`session` argument.
///
/// # Invariant
///
/// A bare message has no command words to bind, so its session is the sticky
/// message session rather than the server's own directory.
/// See `docs/notes/cli-catalog.md`.
fn session_named(
    all: &[CommandSpec],
    message_session: Option<&str>,
    words: &[String],
) -> Option<String> {
    if words.is_empty() {
        return message_session.map(str::to_string);
    }
    let spec = words
        .first()
        .map(|c| c.trim_start_matches('/'))
        .and_then(|c| command_named(all, c))?;
    let arg = spec
        .args
        .iter()
        .find(|a| a.kind.as_deref() == Some("session"))?;
    // The one binder decides what the line says; a half-typed flag value still
    // names a session to complete for.
    let mut tokens = vec![spec.name.clone()];
    tokens.extend(words.iter().skip(1).cloned());
    crate::commands::parse_args(&tokens, Some(spec))
        .ok()
        .and_then(|args| args.word(&arg.name).map(str::to_string))
        .or_else(|| flag_value(words, &arg.name).map(str::to_string))
        .or_else(|| message_session.map(str::to_string))
}

/// The model a line runs on: the one it names, else the one the session it names
/// already has, else the server's own.
fn model_named(ctx: &Ctx<'_>, words: &[String]) -> Option<String> {
    let spec = words
        .first()
        .map(|c| c.trim_start_matches('/'))
        .and_then(|c| command_named(&ctx.all, c))?;
    let named = spec
        .args
        .iter()
        .find(|a| a.kind.as_deref() == Some("model"))
        .and_then(|arg| {
            let mut tokens = vec![spec.name.clone()];
            tokens.extend(words.iter().skip(1).cloned());
            crate::commands::parse_args(&tokens, Some(spec))
                .ok()
                .and_then(|args| args.word(&arg.name).map(str::to_string))
                .or_else(|| flag_value(words, &arg.name).map(str::to_string))
        });
    named
        .or_else(|| {
            session_on_line(ctx.all, ctx.message_session, ctx.sessions, words)
                .and_then(|session| session.model.clone())
        })
        .or_else(|| ctx.default_model.map(str::to_string))
}

/// The published row a command spelling names, bare or skill path.
fn command_named<'a>(all: &'a [CommandSpec], name: &str) -> Option<&'a CommandSpec> {
    all.iter()
        .find(|spec| crate::json_command::matches(spec, name))
}

/// The values an `accepts` publishes for a line that runs on `model`.
///
/// # Invariant
///
/// A model the table does not list accepts anything, so the union is what its
/// completion offers: withholding the list would be this client's opinion. A line
/// that names no model at all gets the same union, for the same reason.
fn accepted_values(accepts: &protocol::Accepts, model: Option<&str>) -> Vec<String> {
    match accepts {
        protocol::Accepts::Same(values) => values.clone(),
        protocol::Accepts::PerModel(table) => match model.and_then(|model| table.get(model)) {
            Some(values) => values.clone(),
            None => accepts.union(),
        },
    }
}

/// The machine a path on the line names, when this server configures it.
///
/// # Invariant
///
/// The `remote://` prefix is the one place a line names a machine: `--remote` is gone, and
/// a completion that still looked for it would offer a peer's paths on a line that names
/// none. A name this server does not configure is no machine here, exactly as a call
/// resolves it. See `docs/notes/cli-catalog.md`.
fn named_machine(words: &[String]) -> Option<String> {
    let stated = flag_value(words, "cwd").or_else(|| flag_value(words, "path"))?;
    let rest = stated.strip_prefix(protocol::meta_prefix())?;
    let (name, _) = rest.split_once('/')?;
    if name.is_empty() || name == protocol::local_machine() || name.eq_ignore_ascii_case("none") {
        return None;
    }
    Some(name.to_string())
}

/// The machine a whole path names, as the key a listing is queued under.
///
/// # Invariant
///
/// [`typed_of`] is the inverse and they are the only two readers: a completion that keyed
/// a listing by anything else would file one machine's answer under another's.
fn machine_of(path: &str) -> String {
    let rest = match path.strip_prefix(protocol::meta_prefix()) {
        Some(rest) => rest,
        None => return String::new(),
    };
    match rest.split_once('/') {
        Some((name, _)) => name.to_string(),
        None => String::new(),
    }
}

/// The prefix a path's listings hang off, and the machine it names.
fn typed_of(path: &str) -> Option<(String, String)> {
    if !path.starts_with(protocol::meta_prefix()) {
        return Some((path.to_string(), String::new()));
    }
    let rest = path.strip_prefix(protocol::meta_prefix())?;
    let (name, tail) = rest.split_once('/')?;
    Some((tail.to_string(), name.to_string()))
}

/// Completes a path against the filesystem of the machine the path itself names.
///
/// # Invariant
///
/// The key is the whole path, machine prefix included: `/home/a` here and `/home/a` on a
/// peer are two listings, and a cache keyed by the directory alone would answer one with
/// the other. What has arrived is offered now and the rest is asked for. A token naming a
/// machine and no directory offers that machine's starting directory alone.
fn remote_paths(ctx: &Ctx, remote: &str, token: &str) -> Vec<Item> {
    let (typed_dir, prefix) = split_path_token(token);
    let asked = format!("{}{remote}/{typed_dir}", protocol::meta_prefix());
    let (cached, arrival) = {
        let inner = ctx.catalog.read();
        match inner.remote_paths.get(&asked) {
            Some((entries, at)) => (Some(entries.clone()), Some(*at)),
            None => (None, None),
        }
    };
    if arrival.is_none_or(|at| at.elapsed() >= REVALIDATE) {
        ctx.catalog.write().wanted.insert(asked, typed_dir.clone());
    }
    let Some(entries) = cached else {
        return Vec::new();
    };
    if typed_dir.is_empty() {
        // The machine and no directory: one candidate, its starting directory.
        return entries
            .iter()
            .find(|item| item.detail == "start")
            .cloned()
            .into_iter()
            .collect();
    }
    entries
        .into_iter()
        .filter(|item| {
            item.label.get(typed_dir.len()..).is_some_and(|name| {
                let name = name.trim_end_matches('/');
                // A dotfile stays out of the way until asked for, as it does locally.
                !(name.starts_with('.') && !prefix.starts_with('.')) && name.starts_with(&prefix)
            })
        })
        .collect()
}

/// The directory a session states as its `config.workspace.cwd`, or `""` when that
/// config names none.
///
/// # Invariant
///
/// The server's own spelling, read as published: this layer composes no `remote://`
/// path for a session's directory, because the server already wrote the one a
/// `new_session` call states back, and a second spelling of the same row is a second
/// answer to the same question. See `docs/notes/client-catalog.md`.
fn session_stated_cwd(session: &SessionInfo) -> &str {
    session
        .config
        .get("workspace")
        .and_then(|workspace| workspace.get("cwd"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

/// The next existing session component below `token`.
///
/// # Invariant
///
/// A candidate never skips a level: a name below the typed parent contributes only
/// its next segment. A segment that is both a session and a parent yields two
/// candidates, the complete session first and then the same segment with its
/// trailing `/` that lets the next Tab descend. See `docs/notes/client-catalog.md`.
fn session_paths(sessions: &[SessionInfo], token: &str) -> Vec<Item> {
    let typed = token.trim_start_matches('/');
    let (parent, prefix) = match typed.rfind('/') {
        Some(at) => (&typed[..at + 1], &typed[at + 1..]),
        None => ("", typed),
    };
    struct Segment {
        base: String,
        exact: bool,
        children: bool,
    }
    let mut segments: Vec<Segment> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for session in sessions {
        let Some(rest) = session.name.strip_prefix(parent) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let Some(next) = rest.split('/').next() else {
            continue;
        };
        if !next.starts_with(prefix) {
            continue;
        }
        let base = format!("{parent}{next}");
        let index = match seen.get(&base) {
            Some(&index) => index,
            None => {
                let index = segments.len();
                seen.insert(base.clone(), index);
                segments.push(Segment {
                    base,
                    exact: false,
                    children: false,
                });
                index
            }
        };
        let segment = &mut segments[index];
        if rest.contains('/') {
            segment.children = true;
        } else {
            segment.exact = true;
        }
    }
    let mut items: Vec<Item> = Vec::new();
    for segment in segments {
        if segment.exact {
            items.push(Item::path(segment.base.clone(), "session"));
        }
        if segment.children {
            items.push(Item::path(format!("{}/", segment.base), "session"));
        }
    }
    items
}

/// The candidates that carry `token` anywhere, not only at the front.
///
/// # Invariant
///
/// A word already typed keeps its place in the list: an exact match sorts first,
/// so Tab on `/send_message` completes nothing rather than reordering the popup.
/// See `docs/notes/cli-catalog.md`.
fn pick<'a>(values: impl Iterator<Item = &'a str>, token: &str, detail: &str) -> Vec<Item> {
    let items: Vec<Item> = values.map(|v| Item::word(v, detail)).collect();
    narrowed(&items, token)
}

/// Candidates containing `token`, prefix first.
///
/// Case-insensitive; whitespace, `-`, and `_` fold together.
///
/// # Invariant
///
/// A list with a label and detail column keeps its order; equals retain input order.
fn narrowed(items: &[Item], token: &str) -> Vec<Item> {
    let token = normalized_match_text(token);
    if token.is_empty() {
        return items.to_vec();
    }
    let mut got: Vec<(Item, String)> = items
        .iter()
        .map(|item| {
            let label = normalized_match_text(&item.label);
            (item.clone(), label)
        })
        .filter(|(_, label)| label.contains(&token))
        .collect();
    got.sort_by_key(|(_, label)| !label.starts_with(&token));
    got.into_iter().map(|(item, _)| item).collect()
}

fn normalized_match_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut separator_pending = false;
    for character in text.chars().flat_map(char::to_lowercase) {
        if character.is_whitespace() || matches!(character, '-' | '_') {
            separator_pending = true;
            continue;
        }
        if separator_pending && !normalized.is_empty() {
            normalized.push('-');
        }
        separator_pending = false;
        normalized.push(character);
    }
    normalized
}

/// The value written after `--flag` on this line, in either spelling.
fn flag_value<'a>(words: &'a [String], flag: &str) -> Option<&'a str> {
    let dashed = format!("--{flag}");
    for (i, word) in words.iter().enumerate() {
        if let Some(value) = word.strip_prefix(&dashed).and_then(|r| r.strip_prefix('=')) {
            return Some(value);
        }
        if *word == dashed {
            return words.get(i + 1).map(String::as_str);
        }
    }
    None
}

/// Lists the filesystem under `base`, keeping the directory part already typed.
///
/// # Invariant
///
/// A directory is offered as its complete path first and then the same path with a
/// trailing `/` for descent; a file is offered only as its complete path. See
/// `docs/notes/client-catalog.md`.
fn paths(base: &Path, token: &str) -> Vec<Item> {
    let (typed_dir, prefix) = split_path_token(token);
    let Ok(entries) = std::fs::read_dir(directory(base, &typed_dir)) else {
        return Vec::new();
    };
    let mut out: Vec<Item> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // Dotfiles stay out of the way until the user asks for them, the
        // way a shell behaves.
        if name.starts_with('.') && !prefix.starts_with('.') {
            continue;
        }
        if !name.starts_with(&prefix) {
            continue;
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            out.push(Item::path(format!("{typed_dir}{name}"), "dir"));
            out.push(Item::path(format!("{typed_dir}{name}/"), "dir"));
        } else {
            out.push(Item::word(format!("{typed_dir}{name}"), "file"));
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

/// The directory part of a path token and the name prefix inside it.
///
/// # Invariant
///
/// A bare drive letter names the drive root, not a name starting with that letter:
/// on Windows `C` and `C:` both mean `C:/`. Read as a prefix it listed the start
/// directory's entries and inserted one of them over the letter the operator typed,
/// which measured as `--cwd C` becoming `--cwd Contacts/`.
fn split_path_token(token: &str) -> (String, String) {
    if cfg!(windows) && !token.is_empty() && token.as_bytes()[0].is_ascii_alphabetic() {
        let bare_drive = match token.len() {
            1 => true,
            2 => token.as_bytes()[1] == b':',
            _ => false,
        };
        if bare_drive {
            return (format!("{}:/", &token[..1]), String::new());
        }
    }
    match token.rfind(['/', '\\']) {
        Some(at) => (token[..at + 1].to_string(), token[at + 1..].to_string()),
        None => (String::new(), token.to_string()),
    }
}

/// The directory `typed` names, relative to `base`, with `~` expanded.
fn directory(base: &Path, typed: &str) -> PathBuf {
    let path = match typed.strip_prefix('~') {
        Some(rest) => match dirs::home_dir() {
            Some(home) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(typed),
        },
        None => PathBuf::from(typed),
    };
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// The line's words as the shell splits them, with a quote still open closed
/// first.
///
/// # Invariant
///
/// A value being typed is unfinished by definition -- that is what the popup is
/// for -- and an unclosed quote makes the whole line unsplittable. What the rest
/// of the completion needs from the words is which command, session and machine
/// the line names, and those are behind the quote, not inside it.
fn words_of(line: &str) -> Vec<String> {
    if let Ok(words) = shell_words::split(line) {
        return words;
    }
    let Some(quote) = open_quote(line) else {
        return Vec::new();
    };
    let mut closed = line.to_string();
    closed.push(quote);
    shell_words::split(&closed).unwrap_or_default()
}

/// The quote the line leaves open, if any.
///
/// # Invariant
///
/// The shell's own two kinds, and an escape read the way it reads one: a value
/// still being typed is not a licence to guess which quote was meant.
fn open_quote(line: &str) -> Option<char> {
    let mut open = None;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match (open, c) {
            (None, '\\') | (Some('"'), '\\') => escaped = true,
            (None, '\'') => open = Some('\''),
            (None, '"') => open = Some('"'),
            (Some('\''), '\'') | (Some('"'), '"') => open = None,
            _ => {}
        }
    }
    open
}

/// Whether a sibling follows the member being filled: another member of this
/// object is already written on the line.
///
/// # Invariant
///
/// Asked of the line, not of the schema: a field the object publishes but nobody
/// wrote is one a sticky entry fills at submission, and a comma before the close
/// would still be a trailing one the server refuses.
/// Whether a member written to end at `from` owes the comma that ends it.
///
/// # Invariant
///
/// The standard's separator rule: a comma stands before what follows, never
/// before a closer and never at the end of the line. The line decides, not the
/// schema, so what a completion writes is JSON the server can read.

/// The object schema at a path of field names, or `None` when the path leaves
/// the shape the catalog published.
///
/// # Invariant
///
/// A property chosen by a sibling's value (`x-completion.schema_of`) is read from
/// what the line states for that sibling, and the search gives up when the line
/// states none yet.
fn schema_at<'a>(
    schema: &'a Value,
    path: &[String],
    levels: &[Vec<(String, Read)>],
) -> Option<&'a Value> {
    let mut at = schema;
    for (depth, name) in path.iter().enumerate() {
        let object = protocol::argschema::deref(schema, at);
        let property = protocol::argschema::properties(object)?.get(name)?;
        let property = protocol::argschema::deref(schema, property);
        at = match protocol::argschema::schema_of(property) {
            Some(sibling) => chosen(property, levels.get(depth), sibling)?,
            None => property,
        };
    }
    Some(protocol::argschema::deref(schema, at))
}

/// The schema a sibling's written value names.
fn chosen<'a>(
    property: &'a Value,
    written: Option<&Vec<(String, Read)>>,
    sibling: &str,
) -> Option<&'a Value> {
    let (_, read) = written?.iter().find(|(name, _)| name == sibling)?;
    let Read::Text(value) = read else {
        return None;
    };
    protocol::argschema::schemas(property)?.get(value)
}

/// One object's field names, as the popup offers them.
///
/// # Invariant
///
/// A name is the whole member it spells (`written`), matched against what the operator
/// has typed of it wherever it falls, and it replaces that token alone. A field the
/// object already states is not offered.
fn keys(
    root: &Value,
    object: &Value,
    fragment: &str,
    range: (usize, usize),
    written_fields: &[(String, Read)],
) -> Vec<Item> {
    let object = protocol::argschema::deref(root, object);
    let Some(properties) = protocol::argschema::properties(object) else {
        return Vec::new();
    };
    let required = protocol::argschema::required(object);
    let mut fields: Vec<(&String, &Value)> = properties
        .iter()
        .filter(|(name, _)| name.contains(fragment))
        .filter(|(name, _)| !written_fields.iter().any(|(held, _)| held == *name))
        .collect();
    // What the command insists on first, then a prefix match; stable, so the
    // document's own order decides between equals.
    fields.sort_by_key(|(name, _)| {
        (
            !required.contains(&name.as_str()),
            !name.starts_with(fragment),
        )
    });
    fields
        .into_iter()
        .map(|(name, property)| {
            let property = protocol::argschema::deref(root, property);
            // The comma that ends this member is written here, with the name.
            let whole = format!(
                "{},",
                match protocol::argschema::enters(property) {
                    true => format!("\"{name}\":{{$0}}"),
                    false => match property.get("type").and_then(Value::as_str) {
                        Some("string") => format!("\"{name}\":\"$0\""),
                        _ => format!("\"{name}\":$0"),
                    },
                }
            );
            written(
                &whole,
                range,
                format!("\"{name}\":"),
                &protocol::argschema::description(property),
            )
        })
        .collect()
}

/// The values one leaf field offers, in the popup's order (`Rank`).
///
/// # Invariant
///
/// What is special to the place comes first, then the window's sticky value, then
/// the values used before it, then the source's own list. A model is read from the
/// object being typed before the line is asked, and a value is written as its
/// leaf's type decides (`Leaf`). See `docs/notes/client-catalog.md`.
fn values(
    property: &Value,
    place: &json_place::Place,
    ctx: &Ctx,
    words: &[String],
    range: (usize, usize),
    schema: &Value,
) -> Vec<Item> {
    let model = named_model(&place.fields).or_else(|| model_named(ctx, words));
    let hint = protocol::argschema::hint(property);
    let leaf = Leaf::from_schema(property);
    let token = |text: &str| -> Option<String> {
        match protocol::argschema::model_ref(property) {
            true => model_value(text),
            false => Some(leaf.token(text)),
        }
    };
    // A closed set is the standard's `enum`, and nothing else has to be asked.
    let closed = property
        .get("enum")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .filter(|value| token(value).is_some())
                .map(|value| Item::word(value, hint.clone()))
                .collect::<Vec<Item>>()
        })
        .unwrap_or_default();
    let source = protocol::argschema::source(property).unwrap_or_default();
    let accepts = protocol::argschema::accepts(property);
    // A value mirroring a named type reads that type off the object being typed.
    let named = match source {
        CompletionSource::OfNamedArgument => leading_sibling(ctx, words, place),
        _ => None,
    };
    // A value mirroring a type remembers what that type does; any other remembers
    // along the fields it sits under.
    let slots: Vec<Slot> = match named.as_deref() {
        Some(kind) => vec![Slot {
            property,
            kind: Some(kind),
            below: &[],
        }],
        None => lineage(schema, &place.path, &place.levels).unwrap_or_default(),
    };
    let mut listed = match closed.is_empty() {
        false => closed,
        true => published(
            &source,
            accepts.as_ref(),
            &hint,
            &place.fragment,
            ctx,
            words,
            model.as_deref(),
            named.as_deref(),
            0,
        ),
    };
    let path_like = hint == "path"
        || matches!(
            &source,
            CompletionSource::Paths | CompletionSource::Sessions
        );
    let fragment = place.fragment.as_str();
    // What is offered goes through one writing: a raw label becomes the token
    // the leaf takes, over the token's whole range.
    let mut candidates: Vec<Item> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    if path_like && !fragment.is_empty() {
        // The path already typed comes before its children.
        candidates.push(Item::path(fragment, "path").ranked(Rank::Special));
    } else if listed.is_empty() {
        items.extend(owed(property, leaf, place, ctx, range));
    }
    let remembered = remembered(&slots, &ctx.remembered);
    if !remembered.is_empty() {
        let names = members(
            &source,
            accepts.as_ref(),
            ctx,
            model.as_deref(),
            named.as_deref(),
        );
        let names = names
            .as_ref()
            .map(|names| names.iter().map(String::as_str).collect::<HashSet<_>>());
        let mut seen: HashSet<String> = candidates
            .iter()
            .chain(items.iter())
            .map(written_value)
            .collect();
        // Remembered ones stand ahead of the source, in the order remembered.
        // docs/notes/client-catalog.md
        let mut promoted: Vec<Item> = Vec::new();
        let mut taken: HashSet<usize> = HashSet::new();
        for (rank, value) in remembered {
            let Some(raw) = raw_of(property, &value) else {
                continue;
            };
            // The source says what is worth offering: a value it cannot name is
            // not one, however well the window remembers it.
            if names
                .as_ref()
                .is_some_and(|names| !names.contains(raw.as_str()))
            {
                continue;
            }
            if !seen.insert(raw.clone()) {
                continue;
            }
            let listed_at = listed
                .iter()
                .position(|item| item.rank == Rank::Source && item.label == raw)
                .filter(|at| !taken.contains(at));
            let text = match &value {
                Value::Object(_) => Some(value.to_string()),
                _ => token(&raw),
            };
            let Some(text) = text else {
                continue;
            };
            match listed_at {
                // A remembered value takes the place of the source's own candidate.
                Some(at) => {
                    taken.insert(at);
                    let mut item = listed[at].clone();
                    item.rank = rank;
                    item.detail = rank.detail().to_string();
                    promoted.push(item);
                }
                None => {
                    if !answers(fragment, path_like, &raw) {
                        continue;
                    }
                    let mut item = written(&caret(leaf, &text), range, text, rank.detail());
                    item.path = path_like;
                    items.push(item.ranked(rank));
                }
            }
        }
        if !promoted.is_empty() {
            let mut at = 0usize;
            listed.retain(|_| {
                let keep = !taken.contains(&at);
                at += 1;
                keep
            });
            candidates.extend(promoted);
        }
    }
    candidates.extend(listed);
    items.extend(candidates.into_iter().filter_map(|item| {
        let value = token(&item.label)?;
        let mut written = written(&caret(leaf, &value), range, value, &item.detail);
        written.path = path_like;
        written.rank = item.rank;
        Some(written)
    }));
    items.sort_by_key(|item| item.rank);
    items
}

/// The values the window remembers for this place: the sticky one, then the ones
/// used before it, newest first.
///
/// # Invariant
///
/// The slot nearest the value decides -- the leaf's own kind, else the nearest field
/// above it that states one -- and an outer slot is asked only while the nearer
/// ones state nothing here. That is the fill's own precedence, the narrower entry
/// first. See `docs/notes/tui-state.md`.
fn remembered(slots: &[Slot], remembered: &Remembered) -> Vec<(Rank, Value)> {
    let kinds = || {
        slots
            .iter()
            .filter_map(|slot| slot.kind.map(|kind| (slot, kind)))
    };
    let mut found = Vec::new();
    for (slot, kind) in kinds() {
        let Some(value) = remembered
            .entries
            .get(kind)
            .and_then(|text| slot.stated(text))
        else {
            continue;
        };
        found.push((Rank::Sticky, value));
        break;
    }
    for (slot, kind) in kinds() {
        let used: Vec<Value> = remembered
            .used
            .of(kind)
            .filter_map(|text| slot.stated(text))
            .collect();
        if used.is_empty() {
            continue;
        }
        found.extend(used.into_iter().map(|value| (Rank::Recent, value)));
        break;
    }
    found
}

/// The slots from the value being completed up to the root argument, nearest first.
fn lineage<'a>(
    schema: &'a Value,
    path: &'a [String],
    levels: &[Vec<(String, Read)>],
) -> Option<Vec<Slot<'a>>> {
    let mut slots = Vec::with_capacity(path.len());
    for depth in 0..path.len() {
        let object = match depth {
            0 => schema,
            _ => schema_at(schema, &path[..depth], levels)?,
        };
        let property = protocol::argschema::properties(protocol::argschema::deref(schema, object))?
            .get(&path[depth])?;
        let property = protocol::argschema::deref(schema, property);
        slots.push(Slot {
            property,
            kind: protocol::argschema::kind(property),
            below: &path[depth + 1..],
        });
    }
    slots.reverse();
    Some(slots)
}

/// Every value one source can name; `None` when it lists a place rather than a set.
fn members(
    source: &CompletionSource,
    accepts: Option<&protocol::Accepts>,
    ctx: &Ctx,
    model: Option<&str>,
    named: Option<&str>,
) -> Option<Vec<String>> {
    if let Some(accepts) = accepts {
        return Some(accepted_values(accepts, model));
    }
    match source {
        CompletionSource::None | CompletionSource::Paths => None,
        CompletionSource::Sessions => Some(
            ctx.sessions
                .iter()
                .map(|session| session.name.clone())
                .collect(),
        ),
        CompletionSource::Static(values) => Some(values.clone()),
        CompletionSource::Arguments => Some(crate::commands::sticky_kinds(ctx.all)),
        CompletionSource::StickyArguments => Some(ctx.remembered.entries.keys().cloned().collect()),
        CompletionSource::Models => Some(ctx.models.iter().map(|row| row.model.clone()).collect()),
        CompletionSource::Remotes => Some(ctx.catalog.read().remotes.iter().cloned().collect()),
        CompletionSource::Skills => Some(
            ctx.catalog
                .skills(&ctx.place)
                .into_iter()
                .map(|item| item.label)
                .collect(),
        ),
        CompletionSource::OfNamedArgument => named
            .and_then(|named| shaped(ctx, named))
            .and_then(|arg| members(&arg.completions, arg.accepts.as_ref(), ctx, model, None)),
    }
}

/// A remembered value as the text a source's own candidate spells it: a model as
/// the roster's `<provider>/<model>`.
fn raw_of(property: &Value, value: &Value) -> Option<String> {
    if protocol::argschema::model_ref(property) {
        return spelled(&read_of(value));
    }
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(on) => Some(on.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Object(_) => Some(value.to_string()),
        _ => None,
    }
}

/// A JSON value as what a finished member reads as.
fn read_of(value: &Value) -> Read {
    match value {
        Value::Object(object) => Read::Object(
            object
                .iter()
                .map(|(name, value)| (name.clone(), read_of(value)))
                .collect(),
        ),
        Value::String(text) => Read::Text(text.clone()),
        other => Read::Text(other.to_string()),
    }
}

/// What a candidate already built names, as its value: a finished token read
/// back, a path taken as it stands.
fn written_value(item: &Item) -> String {
    match serde_json::from_str::<Value>(&item.label) {
        Ok(Value::String(text)) => text,
        Ok(other) => other.to_string(),
        Err(_) => item.label.clone(),
    }
}

/// Whether a remembered value answers the typed fragment, by the source's match rule.
fn answers(fragment: &str, path_like: bool, raw: &str) -> bool {
    match path_like {
        true => raw.starts_with(fragment),
        false => normalized_match_text(raw).contains(&normalized_match_text(fragment)),
    }
}

/// A written token with the caret still inside it.
///
/// # Invariant
///
/// A string token quotes its value, so the caret goes in front of the closing quote:
/// a path a candidate only started (`"remote://local/"`) is one the operator keeps
/// typing into, and a caret outside the quotes would append to the member rather than
/// to the value. Every other leaf's token has no inside, and the caret follows it.
fn caret(leaf: Leaf, token: &str) -> String {
    match leaf {
        Leaf::Text => match token.strip_suffix('"') {
            Some(held) => format!("{held}$0\""),
            None => format!("{token}$0"),
        },
        Leaf::Switch | Leaf::Other => format!("{token}$0"),
    }
}

/// One candidate as what it writes: the whole member, in the token's range.
///
/// # Invariant
///
/// The range is the token the operator is typing -- what stands before the caret and
/// nothing else -- so a candidate rewrites that token and writes nothing behind the
/// caret. The braces an unfinished object owes are the operator's keys.
fn written(whole: &str, range: (usize, usize), label: String, detail: &str) -> Item {
    Item::at(range, whole.to_string(), true, label, detail.to_string())
}

/// What a leaf owes when the catalog publishes nothing for it: a string's quotes,
/// a switch's two readings.
///
/// # Invariant
///
/// A string candidate is the operator's own fragment, closed -- never a value. It is
/// offered only where there is nothing to choose from, and not while a listing is on
/// its way (`Catalog::wants`).
fn owed(
    property: &Value,
    leaf: Leaf,
    place: &json_place::Place,
    ctx: &Ctx,
    range: (usize, usize),
) -> Vec<Item> {
    if ctx.catalog.wants() {
        return Vec::new();
    }
    let hint = protocol::argschema::hint(property);
    let wholes: Vec<String> = match leaf {
        Leaf::Switch => vec!["true".to_string(), "false".to_string()],
        // Both quotes stand: the token is finished, and a finished token is not being typed.
        Leaf::Text if place.quoted => return Vec::new(),
        // An empty string is the two quotes, the caret between them.
        Leaf::Text if place.fragment.is_empty() => vec!["\"$0\"".to_string()],
        // A typed one is that text, closed.
        Leaf::Text => vec![format!("{}$0", leaf.token(&place.fragment))],
        Leaf::Other => return Vec::new(),
    };
    wholes
        .into_iter()
        .filter_map(|whole| {
            let label = whole.replace("$0", "");
            Some(written(&whole, range, label, &hint).ranked(Rank::Special))
        })
        .collect()
}

/// The model a partly typed config names, as the roster spells it.
fn named_model(fields: &[(String, Read)]) -> Option<String> {
    fields
        .iter()
        .find(|(name, _)| name == "model")
        .and_then(|(_, read)| spelled(read))
}

/// What a model field reads as: the roster's `<provider>/<model>`, or the two
/// halves SPEC gives it.
fn spelled(read: &Read) -> Option<String> {
    let half = |name: &str| match fields_of(read).iter().find(|(field, _)| field == name) {
        Some((_, Read::Text(text))) if !text.is_empty() => Some(text.clone()),
        _ => None,
    };
    match read {
        Read::Text(text) => (!text.is_empty()).then(|| text.clone()),
        Read::Object(_) => match (half("provider"), half("model")) {
            (Some(provider), Some(model)) => Some(format!("{provider}/{model}")),
            (None, Some(model)) => Some(model),
            _ => None,
        },
    }
}

/// The fields of a read object; empty for a leaf.
fn fields_of(read: &Read) -> &[(String, Read)] {
    match read {
        Read::Object(fields) => fields,
        Read::Text(_) => &[],
    }
}

/// A model as the object SPEC spells `Model := {provider, model}`.
fn model_value(spelled: &str) -> Option<String> {
    if spelled.is_empty() {
        return None;
    }
    let value = match spelled.split_once('/') {
        Some((provider, model)) => serde_json::json!({ "provider": provider, "model": model }),
        None => serde_json::json!({ "model": spelled }),
    };
    Some(value.to_string())
}

/// The JSON form's completion: a name opens `{}`, then fields and values complete
/// by the published shape.
///
/// # Invariant
///
/// Every insertion is balanced: a name carries the braces it opens, a value its
/// quotes, and each owes only the closers the text has not already written
/// (`json_place::Place`). The popup therefore never leaves a bracket or a quote
/// unmatched. See `docs/notes/client-complete.md`.
fn json_complete(ctx: &Ctx, line: &str, cursor: usize, words: &[String]) -> Offered {
    let lead = line.len() - line.trim_start().len();
    let rest = &line[lead + 1..];
    let (name, tail) = crate::json_command::split(rest);
    let name_end = lead + 1 + name.len();
    let spec = command_named(&ctx.all, &name);
    let after_name = &rest[name.len()..];
    let gap = after_name.len() - after_name.trim_start().len();
    if crate::json_command::is_json(&tail) {
        let brace = name_end + gap;
        if cursor >= brace {
            let Some(spec) = spec else {
                return Offered::default();
            };
            let schema = root_schema(spec);
            return object_completion(
                ctx,
                &schema,
                &name,
                &line[brace..],
                cursor - brace,
                brace,
                words,
            );
        }
        // Before the object the name is still the token being typed.
        return command_names(ctx, &name, lead, name_end);
    }
    // No object yet: completing the name, which opens the object when accepted.
    if cursor <= name_end || tail.is_empty() {
        return command_names(ctx, &name, lead, name_end);
    }
    // A flag-spelled line is not the form this completes; it still parses.
    Offered::default()
}

/// Command names, matched anywhere; accepting one opens its argument object,
/// caret inside.
fn command_names(ctx: &Ctx, fragment: &str, start: usize, end: usize) -> Offered {
    let mut got: Vec<Item> = Vec::new();
    for command in ctx.all {
        if command.name.contains(fragment) {
            got.push(command_item(command, &command.name, start, end));
        }
        if let Some(path) = crate::json_command::skill_spelling(command)
            && path.contains(fragment)
        {
            got.push(command_item(command, &path, start, end));
        }
    }
    // A prefix match is what the operator is most likely typing; stable, so the
    // catalog's order decides between equals.
    got.sort_by_key(|c| !c.label.trim_start_matches('/').starts_with(fragment));
    Offered {
        subject: None,
        items: got,
        start: Some(start),
        end: Some(end),
    }
}

/// One command-name candidate; a command with arguments opens its object.
fn command_item(command: &CommandSpec, name: &str, start: usize, end: usize) -> Item {
    let label = format!("/{name}");
    match command.args.is_empty() {
        true => Item::path(label, command.description.clone()),
        // The name opens the object, and the caret lands inside it.
        false => Item::at(
            (start, end),
            format!("/{name}{{$0}}"),
            true,
            label,
            command.description.clone(),
        ),
    }
}

/// Inside the argument object: field names where a key is expected, leaf values
/// where one is filled.
fn object_completion(
    ctx: &Ctx,
    schema: &Value,
    cmd: &str,
    text: &str,
    at: usize,
    brace: usize,
    words: &[String],
) -> Offered {
    // Only what stands before the caret decides the place: the tail is not read.
    let head = text.get(..at).unwrap_or(text);
    let Some(place) = json_place::place(head, at) else {
        return Offered::default();
    };
    // The token the caret is in; a value takes the comma that ends its member.
    let (start, token_end) = json_place::token_at(text, at);
    let end = match text.get(token_end..) {
        Some(rest) if rest.starts_with(',') => token_end + 1,
        _ => token_end,
    };
    let comma = end > token_end;
    let range = (brace + start, brace + end);
    match place.typing {
        json_place::Typing::Key => {
            // A name stands where a member begins, or inside a name being typed.
            if start == at && !after_opener(text, at) {
                return Offered::default();
            }
            let Some(object) = schema_at(schema, &place.path, &place.levels) else {
                return Offered::default();
            };
            Offered {
                subject: Some(subject_name(cmd, &place.path)),
                start: Some(range.0),
                end: Some(range.1),
                items: keys(schema, object, &place.fragment, range, &place.fields),
            }
        }
        json_place::Typing::Value => {
            let Some((name, parent)) = place.path.split_last() else {
                return Offered::default();
            };
            let Some(object) = schema_at(schema, parent, &place.levels) else {
                return Offered::default();
            };
            let object = protocol::argschema::deref(schema, object);
            let Some(property) =
                protocol::argschema::properties(object).and_then(|held| held.get(name))
            else {
                return Offered::default();
            };
            let property = protocol::argschema::deref(schema, property);
            let hint = protocol::argschema::hint(property);
            let mut items = values(property, &place, ctx, words, range, schema);
            if protocol::argschema::enters(property) {
                // An object field's own candidate: the brace its members go
                // inside, ahead of what the window remembers.
                items.insert(
                    0,
                    written("{$0}", range, "{}".to_string(), &hint).ranked(Rank::Special),
                );
            }
            if comma {
                // The member's own comma, so the caret lands after the separator.
                for item in &mut items {
                    if item.path {
                        item.new_text.push(',');
                    } else {
                        item.new_text = format!("{},$0", item.new_text.replace("$0", ""));
                    }
                }
            }
            Offered {
                subject: Some(subject_name(cmd, &place.path)),
                start: Some(range.0),
                end: Some(range.1),
                items,
            }
        }
    }
}

/// Whether the text before `from` ends at `{` or `,`, the two places a member begins.
fn after_opener(text: &str, from: usize) -> bool {
    let rest = text.get(..from.min(text.len())).unwrap_or("");
    matches!(rest.trim_end().chars().next_back(), Some('{') | Some(','))
}

/// The command's arguments as one JSON Schema document, built by the one builder
/// the model's tool schema uses.
fn root_schema(spec: &CommandSpec) -> Value {
    protocol::argschema::of(&spec.args)
}

/// What the popup asks for: the command at the root, then the fields down to the
/// token.
fn subject_name(cmd: &str, path: &[String]) -> String {
    if path.is_empty() {
        cmd.to_string()
    } else {
        path.join(".")
    }
}

/// The line's words for the context readers: the JSON form projects its fields
/// to the flag spelling they bind as.
fn words_of_line(line: &str) -> Vec<String> {
    let Some(rest) = line.trim_start().strip_prefix('/') else {
        return Vec::new();
    };
    let (name, tail) = crate::json_command::split(rest);
    if crate::json_command::is_json(&tail) {
        return project_json(&name, &tail);
    }
    words_of(line)
}

/// A JSON object's fields as the flag tokens the context readers parse; a
/// half-typed one projects its name alone.
fn project_json(name: &str, tail: &str) -> Vec<String> {
    let mut words = vec![name.to_string()];
    if let Ok(map) = crate::json_command::parse_object(tail) {
        for (field, value) in map {
            words.push(format!("--{field}"));
            words.push(crate::json_command::word(&value));
        }
    }
    words
}
