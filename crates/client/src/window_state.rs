//! The window's own state, in `client.toml` under the client home.
//!
//! See `docs/notes/tui-state.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use serde_json::{Map, Value};

use crate::leaf::Leaf;
use crate::protocol::{self, ArgSpec, Args, CommandSpec};

/// How many wrapped rows one block may fill. Client-side only.
///
/// # Invariant
///
/// `0` caps nothing, and it is the only way to say so: a front-end never has to
/// recognise a sentinel mode or a magic mode name. Any other number is a cap, and
/// a fresh home starts at [`DEFAULT_BLOCK_SIZE`] -- SPEC's `initial: 8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSize(pub usize);

/// What `set_render --block_size` is before anyone says otherwise.
///
/// # Invariant
///
/// This is the only default: `client.toml` absent, unreadable, or holding rubbish all
/// answer this, so a home never starts with a cap nobody typed.
pub const DEFAULT_BLOCK_SIZE: usize = 8;

impl Default for BlockSize {
    fn default() -> Self {
        Self(DEFAULT_BLOCK_SIZE)
    }
}

/// How many rows of history one window keeps as blocks.
///
/// # Invariant
///
/// A renderer-cache margin, never transcript ownership. Evicted rows stay in the
/// client's journal and are asked for again rather than paged back from renderer
/// memory. Zero keeps only the viewport; the default leaves enough room for a page
/// and the rows that just finished. `client.toml`'s `keep_rows` states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepRows(pub usize);

/// What a window keeps before anyone says otherwise.
///
/// # Invariant
///
/// This is the only default: `client.toml` absent, unreadable, or holding rubbish
/// all answer this. See [`KeepRows`].
pub const DEFAULT_KEEP_ROWS: usize = 800;

impl Default for KeepRows {
    fn default() -> Self {
        Self(DEFAULT_KEEP_ROWS)
    }
}

impl KeepRows {
    /// A number of rows, or the way to name one.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().parse::<usize>() {
            Ok(rows) => Ok(Self(rows)),
            _ => Err(format!(
                "no row count {raw:?}: expected a non-negative integer"
            )),
        }
    }

    /// Loads `client_home/client.toml`; a missing or unreadable file keeps the default.
    pub fn load(client_home: &Path) -> Self {
        read_file(&client_home.join("client.toml"))
            .keep_rows
            .as_deref()
            .and_then(|raw| KeepRows::parse(raw).ok())
            .unwrap_or_default()
    }
}

impl BlockSize {
    /// A size, or the way to name one; there is no silent default.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().parse::<usize>() {
            Ok(lines) => Ok(Self(lines)),
            Err(_) => Err(format!(
                "no block size {raw:?}: `0` caps nothing, any other number is the most rows \
                 one block fills; the settings worth typing are {}",
                protocol::BLOCK_SIZES.join(", ")
            )),
        }
    }

    /// Loads `client_home/client.toml`; a missing or unreadable file caps nothing.
    pub fn load(client_home: &Path) -> Self {
        read_file(&client_home.join("client.toml"))
            .block_size
            .as_deref()
            .and_then(|raw| BlockSize::parse(raw).ok())
            .unwrap_or_default()
    }

    pub fn save(self, client_home: &Path) -> anyhow::Result<()> {
        let path = client_home.join("client.toml");
        let mut file = read_file(&path);
        file.block_size = Some(self.0.to_string());
        write_file(&path, &file)
    }
}

/// The columns a box leaves to its pane on each side. Client-side only.
///
/// # Invariant
///
/// A width, never a mode: `0` is a box that touches both edges of its window, and
/// every other number is that many columns on the left and as many on the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxEdge(pub usize);

impl Default for BoxEdge {
    /// SPEC's starting margin: a box drawn edge to edge leaves nothing to grab.
    fn default() -> Self {
        Self(protocol::DEFAULT_BOX_EDGE)
    }
}

impl BoxEdge {
    /// A width, or the way to name one.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().parse::<usize>() {
            Ok(columns) => Ok(Self(columns)),
            Err(_) => Err(format!(
                "no box edge {raw:?}: the columns a box leaves to its pane on each \
                 side; widths worth typing are {}",
                protocol::BOX_EDGES.join(", ")
            )),
        }
    }

    /// Loads `client_home/client.toml`; a missing file is the default margin.
    pub fn load(client_home: &Path) -> Self {
        read_file(&client_home.join("client.toml"))
            .box_edge
            .as_deref()
            .and_then(|raw| BoxEdge::parse(raw).ok())
            .unwrap_or_default()
    }

    pub fn save(self, client_home: &Path) -> anyhow::Result<()> {
        let path = client_home.join("client.toml");
        let mut file = read_file(&path);
        file.box_edge = Some(self.0.to_string());
        write_file(&path, &file)
    }
}

/// Which sessions are shown: `set_render_session --show`.
///
/// # Invariant
///
/// It is a view, never a deletion: a session left hidden keeps every block it ever
/// carried, so showing it again brings the whole history back. A session nobody
/// set is hidden: a window draws what it was told to draw, and a session it
/// never named is not one of them.
pub struct Shown {
    path: PathBuf,
    show: BTreeMap<String, bool>,
}

impl Shown {
    /// Loads `client_home/client.toml`; a missing file shows nothing.
    pub fn load(client_home: &Path) -> Self {
        let path = client_home.join("client.toml");
        let show = read_file(&path)
            .render_session
            .into_iter()
            .filter_map(|e| stored_show(&e.value).map(|show| (e.name, show)))
            .collect();
        Self { path, show }
    }

    /// Whether this session gets a window beside the list; nobody set is hidden.
    pub fn is_shown(&self, name: &str) -> bool {
        self.show.get(name).copied().unwrap_or(false)
    }

    /// Every name that is shown, in the order the file keeps them.
    pub fn names(&self) -> Vec<String> {
        self.show
            .iter()
            .filter(|(_, show)| **show)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn set(&mut self, name: &str, show: bool) -> anyhow::Result<()> {
        self.show.insert(name.to_string(), show);
        self.save()
    }

    /// Writes this section into the file the caller already has open.
    fn apply(&self, file: &mut File) {
        file.render_session = self
            .show
            .iter()
            .map(|(name, show)| Entry {
                name: name.clone(),
                value: show.to_string(),
            })
            .collect();
    }

    /// Shows one session and hides the rest, in one write, counting what closed.
    ///
    /// # Invariant
    ///
    /// One save for the whole change: a name closed here is a view like any
    /// other, and the file never holds a state the operator never had. The count
    /// is the windows that were open, so the line the operator reads says what
    /// the click did. `known` is which names are sessions now: an entry a deleted
    /// name left is not a window.
    pub fn solo(&mut self, name: &str, known: impl Fn(&str) -> bool) -> anyhow::Result<usize> {
        let closed = self
            .show
            .iter()
            .filter(|(held, show)| **show && held.as_str() != name && known(held))
            .count();
        for (held, show) in self.show.iter_mut() {
            *show = held == name;
        }
        self.show.insert(name.to_string(), true);
        self.save()?;
        Ok(closed)
    }

    /// Replaces the shown set with `names`, in one write, counting what closed.
    ///
    /// # Invariant
    ///
    /// The range click's one save. A name outside the set stays in the map as
    /// hidden, the way [`Self::set`] leaves one, so render history is kept; a
    /// name in the set that was never drawn is inserted, the way `solo`
    /// inserts its own. `known` is which names are sessions now: an entry a
    /// deleted name left is not a window and is not counted.
    pub fn show_set(
        &mut self,
        names: &[&str],
        known: impl Fn(&str) -> bool,
    ) -> anyhow::Result<usize> {
        let wanted: BTreeSet<&str> = names.iter().copied().collect();
        let closed = self
            .show
            .iter()
            .filter(|(held, show)| **show && !wanted.contains(held.as_str()) && known(held))
            .count();
        for (held, show) in self.show.iter_mut() {
            *show = wanted.contains(held.as_str());
        }
        for name in names {
            self.show.insert((*name).to_string(), true);
        }
        self.save()?;
        Ok(closed)
    }

    fn save(&self) -> anyhow::Result<()> {
        let mut file = read_file(&self.path);
        self.apply(&mut file);
        write_file(&self.path, &file)
    }
}

/// Which sessions belong to this client: `set_client_session --config`.
///
/// # Invariant
///
/// Only a session that belongs to this client announces its turn end, and
/// membership is stated, never inferred from what the window drew: SPEC's
/// default is true for a session *created* in this client and false for every
/// other. A subagent, a mentor or a monitor the operator once looked at is not
/// one of its own, however long its pane stayed open. See
/// `docs/notes/client-notice.md`.
pub struct ClientMark {
    path: PathBuf,
    client: BTreeMap<String, bool>,
}

impl ClientMark {
    /// Loads `client_home/client.toml`; a session without an entry is not this
    /// client's.
    pub fn load(client_home: &Path) -> Self {
        let path = client_home.join("client.toml");
        let client = read_file(&path)
            .client_session
            .into_iter()
            .filter_map(|e| stored_show(&e.value).map(|mark| (e.name, mark)))
            .collect();
        Self { path, client }
    }

    pub fn is_client(&self, name: &str) -> bool {
        self.client.get(name).copied().unwrap_or(false)
    }

    /// Every session stated as this client's own.
    fn names(&self) -> Vec<String> {
        self.client
            .iter()
            .filter(|(_, mark)| **mark)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Whether membership was ever stated: a file written before this rule has
    /// no `client_session` section at all.
    fn stated(&self) -> bool {
        !self.client.is_empty()
    }

    /// The one-time seed, in one write: the sessions a window draws become its
    /// own; every other name falls to false.
    fn seed(&mut self, names: &[String]) -> anyhow::Result<()> {
        for name in names {
            self.client.insert(name.clone(), true);
        }
        let mut file = read_file(&self.path);
        self.apply(&mut file);
        write_file(&self.path, &file)
    }

    fn set(&mut self, name: &str, client: bool) -> anyhow::Result<()> {
        self.client.insert(name.to_string(), client);
        let mut file = read_file(&self.path);
        self.apply(&mut file);
        write_file(&self.path, &file)
    }

    fn apply(&self, file: &mut File) {
        file.client_session = self
            .client
            .iter()
            .map(|(name, client)| Entry {
                name: name.clone(),
                value: client.to_string(),
            })
            .collect();
    }
}

/// `--show` as a value, or what is wrong with it: never a silent default.
pub fn parse_show(raw: &str) -> Result<bool, String> {
    match raw.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "no show value {other:?}; it takes {}",
            protocol::SHOW_VALUES.join(", ")
        )),
    }
}

/// A stored value as a show state, including the three words a mode once spelled.
fn stored_show(raw: &str) -> Option<bool> {
    match raw.trim() {
        "true" | "full" | "line" => Some(true),
        "false" | "none" => Some(false),
        _ => None,
    }
}

/// The pre-rename key for sticky arguments: read once, then rewritten
/// under `sticky_cmd_arguments`.
const OLD_STICKY_KEY: &str = "persistant_cmd_arguments";

/// `~/.gongga-client/client.toml`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    sticky_cmd_arguments: Vec<Entry>,
    #[serde(default)]
    block_size: Option<String>,
    /// `set_render --box_edge`: the columns a box leaves to its pane on each side.
    #[serde(default)]
    box_edge: Option<String>,
    /// How many rows of history one window keeps as blocks.
    #[serde(default)]
    keep_rows: Option<String>,
    /// `set_render_session`: the mode each named session is drawn in.
    #[serde(default)]
    render_session: Vec<Entry>,
    /// `set_client_session`: which named sessions belong to this client.
    #[serde(default)]
    client_session: Vec<Entry>,
    /// Where `connect_server` last pointed this client.
    #[serde(default)]
    connection: Option<Stored>,
}

/// The server the window was told to use, as the file spells it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    ip: Option<String>,
    port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    name: String,
    value: String,
}

/// The sticky entries the window remembers, keyed by argument *kind*.
pub struct Sticky {
    path: PathBuf,
    args: BTreeMap<String, String>,
}

impl Sticky {
    /// Loads from `client_home/client.toml`; a missing file yields none.
    pub fn load(client_home: &Path) -> Self {
        let path = client_home.join("client.toml");
        let args = read_file(&path)
            .sticky_cmd_arguments
            .into_iter()
            .map(|e| (e.name, e.value))
            .collect();
        Self { path, args }
    }

    fn save(&self) -> anyhow::Result<()> {
        let mut file = read_file(&self.path);
        file.sticky_cmd_arguments = self
            .args
            .iter()
            .map(|(name, value)| Entry {
                name: name.clone(),
                value: value.clone(),
            })
            .collect();
        write_file(&self.path, &file)
    }

    /// Fills what the caller omitted, from the entries the spec declares.
    ///
    /// # Invariant
    ///
    /// A value lands only on an argument whose `kind` names it and the line left open: a
    /// required one, a `session` one (SPEC's default is `caller()`, which here is the
    /// sticky entry), and a structured value SPEC marks `# sticky`. A struct update and
    /// every other defaulted argument are left alone. See `docs/notes/tui-state.md`.
    pub fn fill(&self, spec: Option<&CommandSpec>, args: &mut Args) {
        let Some(spec) = spec else { return };
        for a in &spec.args {
            match &a.schema {
                Some(schema) if !a.update => self.fill_struct(a, schema, args),
                Some(_) => {}
                None => self.fill_one(a, args),
            }
        }
    }

    /// One argument, one entry: fill when omitted and an entry names its kind.
    fn fill_one(&self, a: &ArgSpec, args: &mut Args) {
        // A session argument's default is the caller, which here is the sticky entry.
        let caller = a.kind.as_deref() == Some("session");
        if args.contains_key(&a.name) || !(a.required || caller) {
            return;
        }
        let Some(kind) = a.kind.as_deref() else {
            return;
        };
        if let Some(v) = self.args.get(kind) {
            args.insert(a.name.clone(), v.clone());
        }
    }

    /// A structured value, filled by the entry of its own type and by the entries of
    /// the types its fields carry.
    ///
    /// # Invariant
    ///
    /// The line wins, then the narrower entry (`model` over `model_config` over
    /// `config`), and a field with a default is never filled at any depth: it is the
    /// value the type already chose. An object no entry contributed to is left out
    /// instead of sent empty.
    fn fill_struct(&self, a: &ArgSpec, schema: &Value, args: &mut Args) {
        let stated = args.get(&a.name).cloned();
        let Some(value) = self.value_of(schema, a.kind.as_deref(), stated.as_ref()) else {
            return;
        };
        if stated.as_ref() == Some(&value) {
            return;
        }
        args.insert(a.name.clone(), value);
    }

    /// One value of a structured type: the entry its kind names, under what the line
    /// stated.
    fn value_of(
        &self,
        schema: &Value,
        kind: Option<&str>,
        stated: Option<&Value>,
    ) -> Option<Value> {
        let mut object = kind
            .and_then(|kind| self.object_of(kind, schema))
            .unwrap_or_default();
        let stated_object = stated.and_then(Value::as_object);
        for (name, property) in protocol::argschema::properties(schema)
            .into_iter()
            .flatten()
        {
            let stated_field = stated_object.and_then(|object| object.get(name));
            if protocol::argschema::is_struct(property) {
                // A defaulted struct is the type's decision: fill it only when the line stated it.
                if stated_field.is_none() && protocol::argschema::default(property).is_some() {
                    continue;
                }
                if let Some(filled) =
                    self.value_of(property, protocol::argschema::kind(property), stated_field)
                {
                    object.insert(name.clone(), filled);
                }
                continue;
            }
            if let Some(stated_field) = stated_field {
                object.insert(name.clone(), stated_field.clone());
                continue;
            }
            if protocol::argschema::default(property).is_some() {
                continue;
            }
            if let Some(value) =
                protocol::argschema::kind(property).and_then(|kind| self.args.get(kind))
            {
                object.insert(name.clone(), leaf_value(property, value));
            }
        }
        (!object.is_empty()).then_some(Value::Object(object))
    }

    /// One entry as an object of this shape; anything else is not one.
    fn object_of(&self, kind: &str, schema: &Value) -> Option<Map<String, Value>> {
        let text = self.args.get(kind)?;
        let Value::Object(object) = serde_json::from_str(text).ok()? else {
            return None;
        };
        Some(prune(schema, object))
    }

    /// What a line stated, as the entries its types keep.
    ///
    /// # Invariant
    ///
    /// A field with a default is left out at every depth: the type decides it. The
    /// wider type keeps the whole object (merged into what it already held, because
    /// an update is a delta) and each field with a kind keeps its own.
    pub fn absorb(&self, spec: &CommandSpec, typed: &Args) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for a in &spec.args {
            let Some(stated) = typed.get(&a.name) else {
                continue;
            };
            let Some(schema) = &a.schema else {
                if let Some(kind) = a.kind.as_deref() {
                    pairs.push((kind.to_string(), crate::json_command::word(stated)));
                }
                continue;
            };
            let Value::Object(object) = stated else {
                continue;
            };
            let kept = prune(schema, object.clone());
            if kept.is_empty() {
                continue;
            }
            if let Some(kind) = a.kind.as_deref() {
                let whole = self.merged(kind, &kept);
                pairs.push((kind.to_string(), whole));
            }
            self.nested_kinds(schema, &kept, &mut pairs);
        }
        pairs
    }

    /// One stated object merged into what its type already held.
    fn merged(&self, kind: &str, kept: &Map<String, Value>) -> String {
        let held = self
            .args
            .get(kind)
            .and_then(|text| serde_json::from_str(text).ok());
        match held {
            Some(Value::Object(mut object)) => {
                overlay(&mut object, kept);
                Value::Object(object).to_string()
            }
            _ => Value::Object(kept.clone()).to_string(),
        }
    }

    /// The fields of one object that carry a sticky type of their own.
    fn nested_kinds(
        &self,
        schema: &Value,
        object: &Map<String, Value>,
        pairs: &mut Vec<(String, String)>,
    ) {
        for (name, property) in protocol::argschema::properties(schema)
            .into_iter()
            .flatten()
        {
            let Some(value) = object.get(name) else {
                continue;
            };
            if !protocol::argschema::is_struct(property) {
                if let Some(kind) = protocol::argschema::kind(property) {
                    pairs.push((kind.to_string(), crate::json_command::word(value)));
                }
                continue;
            }
            let Value::Object(map) = value else {
                continue;
            };
            let kept = prune(property, map.clone());
            if kept.is_empty() {
                continue;
            }
            if let Some(kind) = protocol::argschema::kind(property) {
                let whole = self.merged(kind, &kept);
                pairs.push((kind.to_string(), whole));
            }
            self.nested_kinds(property, &kept, pairs);
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.args.keys().cloned().collect()
    }

    pub fn get(&self, kind: &str) -> Option<&str> {
        self.args.get(kind).map(String::as_str)
    }

    pub fn set(&mut self, kind: &str, value: &str) -> anyhow::Result<()> {
        self.args.insert(kind.to_string(), value.to_string());
        self.save()
    }

    /// Returns false when there was nothing to remove.
    pub fn del(&mut self, kind: &str) -> anyhow::Result<bool> {
        match self.args.remove(kind) {
            Some(_) => self.save().map(|()| true),
            None => Ok(false),
        }
    }
}

/// What an object may keep: the fields with no default, at every depth.
///
/// # Invariant
///
/// A default is the type's decision, so an entry that reached this far with one is
/// a value from an older build or a hand edit -- and it is dropped here rather than
/// sent. A member the schema does not know is dropped too: an entry may not invent
/// a field. See `docs/notes/tui-state.md`.
fn prune(schema: &Value, object: Map<String, Value>) -> Map<String, Value> {
    let mut kept = Map::new();
    for (name, property) in protocol::argschema::properties(schema)
        .into_iter()
        .flatten()
    {
        let Some(value) = object.get(name) else {
            continue;
        };
        if protocol::argschema::is_struct(property) {
            if let Value::Object(map) = value {
                let pruned = prune(property, map.clone());
                if !pruned.is_empty() {
                    kept.insert(name.clone(), Value::Object(pruned));
                }
            }
        } else if protocol::argschema::default(property).is_none() {
            kept.insert(name.clone(), value.clone());
        }
    }
    kept
}

/// One object laid over another: what both name is merged, and the newer wins.
fn overlay(into: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (name, value) in from {
        match (into.get_mut(name), value) {
            (Some(Value::Object(lower)), Value::Object(upper)) => overlay(lower, upper),
            _ => {
                into.insert(name.clone(), value.clone());
            }
        }
    }
}

/// One stored entry as the value a structured leaf takes.
///
/// # Invariant
///
/// The stated type decides what the text is on the wire, through the reading the
/// completion writes with (`Leaf`): a switch is a boolean, a string keeps the word.
/// A model is the object SPEC spells, or its flat `provider/model` word.
/// See `docs/notes/tui-state.md`.
fn leaf_value(property: &Value, text: &str) -> Value {
    if protocol::argschema::model_ref(property) {
        return serde_json::from_str(text).unwrap_or(Value::String(text.to_string()));
    }
    Leaf::from_schema(property).value(text)
}

/// What an accepted command writes back: the sticky entries it stated, and the
/// session it created in this client.
///
/// # Invariant
///
/// It is what the answer confirms, not the command: the window holds it until
/// the `cmd_result` says the command ran, so a refused line leaves the file as
/// it was. Membership is here for the same reason -- a session exists only once
/// the server said so.
pub struct Follow {
    pub sticky: Vec<(String, String)>,
    pub created: Option<String>,
}

/// Everything the window keeps between runs.
pub struct State {
    home: PathBuf,
    client_home: PathBuf,
    sticky: Sticky,
    shown: Shown,
    client: ClientMark,
    block_size: BlockSize,
    box_edge: BoxEdge,
    keep_rows: KeepRows,
}

impl State {
    /// Reads every section of `client_home/client.toml` once.
    ///
    /// # Invariant
    ///
    /// `home` is the harness home and is kept only for what a window *reads* from
    /// it (the skills a completion offers). Nothing here writes to it.
    pub fn load(home: &Path, client_home: &Path) -> Self {
        let mut state = Self {
            home: home.to_path_buf(),
            client_home: client_home.to_path_buf(),
            sticky: Sticky::load(client_home),
            shown: Shown::load(client_home),
            client: ClientMark::load(client_home),
            block_size: BlockSize::load(client_home),
            box_edge: BoxEdge::load(client_home),
            keep_rows: KeepRows::load(client_home),
        };
        state.seed_membership();
        state
    }

    /// A file that never stated membership seeds it once from what it draws.
    ///
    /// # Invariant
    ///
    /// The default before this rule counted every session the window had ever
    /// named, so such a file carries no answer at all. The sessions it draws are
    /// the operator's own; the rest -- every subagent, mentor and monitor it once
    /// looked at -- fall to false. Only while nothing was ever stated, so a mark
    /// the operator wrote is never overwritten. See `docs/notes/client-notice.md`.
    fn seed_membership(&mut self) {
        if self.client.stated() {
            return;
        }
        let shown = self.shown.names();
        if shown.is_empty() {
            return;
        }
        let _ = self.client.seed(&shown);
    }

    pub fn sticky(&self) -> &Sticky {
        &self.sticky
    }

    /// The names shown beside the list, in the file's order.
    pub fn shown_names(&self) -> Vec<String> {
        self.shown.names()
    }

    pub fn is_shown(&self, name: &str) -> bool {
        self.shown.is_shown(name)
    }

    /// Whether this session belongs to this client, and so announces its turn end.
    pub fn is_client(&self, name: &str) -> bool {
        self.client.is_client(name)
    }

    /// Every session that belongs to this client, for the toast gate.
    ///
    /// # Invariant
    ///
    /// The same answer [`Self::is_client`] gives, so the gate and the line the
    /// operator reads cannot disagree: only a stated mark counts.
    pub fn client_names(&self) -> Vec<String> {
        self.client.names()
    }

    /// Sets one session's client flag without touching any other section.
    pub fn set_client(&mut self, name: &str, client: bool) -> anyhow::Result<()> {
        self.client.set(name, client)
    }

    pub fn block_size(&self) -> BlockSize {
        self.block_size
    }

    /// The renderer's margin beyond its viewport; the journal remains complete.
    pub fn keep_rows(&self) -> KeepRows {
        self.keep_rows
    }

    pub fn box_edge(&self) -> BoxEdge {
        self.box_edge
    }

    /// The harness home, for what a window reads from it (the skills on offer).
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn set_sticky(&mut self, kind: &str, value: &str) -> anyhow::Result<()> {
        self.sticky.set(kind, value)
    }

    /// Writes one entry and answers whether it was a change.
    ///
    /// # Invariant
    ///
    /// "Changed" is a different value, not another setting of the same one: a
    /// line that repeats the model it already had is no reason to forget what
    /// belongs to that model.
    pub fn change_sticky(&mut self, kind: &str, value: &str) -> anyhow::Result<bool> {
        let changed = self.sticky.get(kind) != Some(value);
        self.sticky.set(kind, value)?;
        Ok(changed)
    }

    /// Forgets the entries that follow one that changed -- SPEC's `sticky to xxx`.
    ///
    /// # Invariant
    ///
    /// The dependencies are the published catalog's, passed in, and never a list
    /// here: a value that belongs to a model or a machine is not carried to the
    /// next one, and which values those are is the command's own statement.
    /// Answers the kinds it forgot, so the window can say so.
    pub fn forget_followers(&mut self, changed: &str, follows: &[(String, String)]) -> Vec<String> {
        let mut gone = Vec::new();
        for (kind, parent) in follows {
            if parent != changed || kind == changed || self.sticky.get(kind).is_none() {
                continue;
            }
            if self.sticky.del(kind).unwrap_or(false) {
                gone.push(kind.clone());
            }
        }
        gone
    }

    pub fn del_sticky(&mut self, kind: &str) -> anyhow::Result<bool> {
        self.sticky.del(kind)
    }

    /// Writes one session's mode down, keeping every other section of the file.
    pub fn set_shown(&mut self, name: &str, show: bool) -> anyhow::Result<()> {
        self.shown.set(name, show)
    }

    /// Makes one session the only one shown; answers how many windows closed.
    pub fn show_only(&mut self, name: &str, known: impl Fn(&str) -> bool) -> anyhow::Result<usize> {
        self.shown.solo(name, known)
    }

    /// Replaces the shown set with `names` in one write; answers how many
    /// windows closed. The range click's entry point.
    pub fn show_set(
        &mut self,
        names: &[&str],
        known: impl Fn(&str) -> bool,
    ) -> anyhow::Result<usize> {
        self.shown.show_set(names, known)
    }

    pub fn set_block_size(&mut self, size: BlockSize) -> anyhow::Result<()> {
        self.block_size = size;
        size.save(&self.client_home)
    }

    pub fn set_box_edge(&mut self, edge: BoxEdge) -> anyhow::Result<()> {
        self.box_edge = edge;
        edge.save(&self.client_home)
    }

    /// The server the last `connect_server` pointed this window at.
    ///
    /// # Invariant
    ///
    /// Read once, when the window starts: from then on the address in force is
    /// the one this process dials, not the one a file says.
    pub fn connection(&self) -> Option<SocketAddr> {
        let stored = read_file(&self.client_home.join("client.toml")).connection?;
        // Parsed, not formatted: `"::1:9700"` is not an address, and a file
        // that was right must not fall back to the default.
        let ip: std::net::IpAddr = stored.ip.as_deref().unwrap_or("127.0.0.1").parse().ok()?;
        Some(SocketAddr::new(ip, stored.port))
    }

    pub fn remember(&self, addr: SocketAddr) -> anyhow::Result<()> {
        let path = self.client_home.join("client.toml");
        let mut file = read_file(&path);
        file.connection = Some(Stored {
            ip: Some(addr.ip().to_string()),
            port: addr.port(),
        });
        write_file(&path, &file)
    }
}

/// Copies a `client.toml` from the harness home into a client home that has none.
///
/// # Invariant
///
/// The file used to live in the harness home, so a home that predates the move
/// keeps what the operator set: the copy is what later writes keep, and the
/// original is left in place for a build that still reads it. Copying happens
/// only when the destination is absent, so a second window never rewinds a
/// first one's settings.
pub fn adopt_legacy(home: &Path, client_home: &Path) {
    let old = home.join("client.toml");
    let new = client_home.join("client.toml");
    if new.exists() || !old.is_file() {
        return;
    }
    if std::fs::create_dir_all(client_home).is_ok() {
        let _ = std::fs::copy(&old, &new);
    }
}

/// Reads what is on disk so one writer keeps the other's section.
fn read_file(path: &Path) -> File {
    let Ok(text) = std::fs::read_to_string(path) else {
        return File::default();
    };
    let Ok(mut value) = toml::from_str::<toml::Value>(&text) else {
        return File::default();
    };
    fold_old_sticky_key(&mut value);
    File::deserialize(value).unwrap_or_default()
}

/// Moves the pre-rename key under the current one.
///
/// # Invariant
///
/// A file carrying both keys keeps every pair; on a name clash the current key
/// wins, because that is the one a later write keeps.
fn fold_old_sticky_key(value: &mut toml::Value) {
    let Some(root) = value.as_table_mut() else {
        return;
    };
    let Some(old) = root.remove(OLD_STICKY_KEY) else {
        return;
    };
    let mut merged = old.as_array().cloned().unwrap_or_default();
    match root.get("sticky_cmd_arguments") {
        Some(toml::Value::Array(new)) => merged.extend(new.iter().cloned()),
        // A malformed current key is left for the parser to reject.
        Some(_) => return,
        None => {}
    }
    root.insert(
        "sticky_cmd_arguments".to_string(),
        toml::Value::Array(merged),
    );
}

fn write_file(path: &Path, file: &File) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, toml::to_string_pretty(file)?)?;
    Ok(())
}
