//! The window's own state, in `client.toml` under the client home.
//!
//! See `docs/notes/tui-state.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use serde_json::{Map, Value};

use crate::protocol::{self, ArgSpec, Args, CommandSpec};
use crate::sticky_value::{Entries, prune, value_of};
use crate::used::Used;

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

/// The columns each shown window gives its history outline. Client-side only.
///
/// # Invariant
///
/// A width, never a mode: `0` folds the outline away and the events keep the whole
/// width; every other number is that many columns on the right of the events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineWidth(pub usize);

impl Default for OutlineWidth {
    fn default() -> Self {
        Self(protocol::DEFAULT_OUTLINE_WIDTH)
    }
}

impl OutlineWidth {
    /// A width, or the way to name one.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().parse::<usize>() {
            Ok(columns) => Ok(Self(columns)),
            Err(_) => Err(format!(
                "no outline width {raw:?}: the columns a window gives its outline; \
                 widths worth typing are {}",
                protocol::OUTLINE_WIDTHS.join(", ")
            )),
        }
    }

    /// Loads `client_home/client.toml`; a missing file is the default width.
    pub fn load(client_home: &Path) -> Self {
        read_file(&client_home.join("client.toml"))
            .outline_width
            .as_deref()
            .and_then(|raw| OutlineWidth::parse(raw).ok())
            .unwrap_or_default()
    }

    pub fn save(self, client_home: &Path) -> anyhow::Result<()> {
        let path = client_home.join("client.toml");
        let mut file = read_file(&path);
        file.outline_width = Some(self.0.to_string());
        write_file(&path, &file)
    }
}

/// Which outline nodes are key nodes: `set_outline_mark`, this client's own.
///
/// # Invariant
///
/// A mark is a view, never server state: it is kept per session and transcript
/// index, the index is append-only, so a mark names the same answer across
/// restarts and checkpoints. Two clients mark independently; a session nobody
/// marked has no key nodes. A name a deleted session left marks nothing.
#[derive(Debug, Default)]
pub struct OutlineMarks {
    path: PathBuf,
    marks: BTreeMap<String, BTreeSet<i64>>,
}

impl OutlineMarks {
    /// Loads `client_home/client.toml`; a missing file marks nothing.
    pub fn load(client_home: &Path) -> Self {
        let path = client_home.join("client.toml");
        let marks = read_file(&path)
            .outline_mark
            .into_iter()
            .map(|entry| {
                let indexes = entry
                    .value
                    .split(',')
                    .filter_map(|raw| raw.trim().parse::<i64>().ok())
                    .collect();
                (entry.name, indexes)
            })
            .collect();
        Self { path, marks }
    }

    /// Whether this client marks the node at `index` of `session` as key.
    pub fn marked(&self, session: &str, index: i64) -> bool {
        self.marks
            .get(session)
            .is_some_and(|indexes| indexes.contains(&index))
    }

    /// States one node's mark, in one write; an unmark leaves no empty entry.
    pub fn set(&mut self, session: &str, index: i64, marked: bool) -> anyhow::Result<()> {
        let indexes = self.marks.entry(session.to_string()).or_default();
        match marked {
            true => indexes.insert(index),
            false => indexes.remove(&index),
        };
        if indexes.is_empty() {
            self.marks.remove(session);
        }
        self.save()
    }

    /// Writes this section into the file the caller already has open.
    fn apply(&self, file: &mut File) {
        file.outline_mark = self
            .marks
            .iter()
            .map(|(name, indexes)| Entry {
                name: name.clone(),
                value: indexes
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            })
            .collect();
    }

    fn save(&self) -> anyhow::Result<()> {
        let mut file = read_file(&self.path);
        self.apply(&mut file);
        write_file(&self.path, &file)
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

/// A stored value as a show state.
fn stored_show(raw: &str) -> Option<bool> {
    match raw.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// `~/.gongga-client/client.toml`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    sticky_cmd_arguments: Vec<Entry>,
    /// The values each sticky kind was used with before the one in force.
    #[serde(default)]
    used_cmd_arguments: Vec<Entry>,
    #[serde(default)]
    block_size: Option<String>,
    /// `set_render --box_edge`: the columns a box leaves to its pane on each side.
    #[serde(default)]
    box_edge: Option<String>,
    /// `set_render --outline_width`: the columns a window gives its history outline.
    #[serde(default)]
    outline_width: Option<String>,
    /// `set_outline_mark`: the key nodes each named session's outline marks.
    #[serde(default)]
    outline_mark: Vec<Entry>,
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

/// A section's rows as the pairs the state reads.
fn pairs(entries: Vec<Entry>) -> Vec<(String, String)> {
    entries
        .into_iter()
        .map(|entry| (entry.name, entry.value))
        .collect()
}

/// The rows a section is written from.
fn entries<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Entry> {
    pairs
        .map(|(name, value)| Entry {
            name: name.to_string(),
            value: value.to_string(),
        })
        .collect()
}

/// The sticky entries the window remembers, keyed by kind, and the values used
/// before them.
pub struct Sticky {
    path: PathBuf,
    args: Entries,
    used: Arc<Used>,
}

impl Sticky {
    /// Loads from `client_home/client.toml`; a missing file yields none.
    pub fn load(client_home: &Path) -> Self {
        let path = client_home.join("client.toml");
        let file = read_file(&path);
        Self {
            path,
            args: pairs(file.sticky_cmd_arguments).into_iter().collect(),
            used: Arc::new(Used::load(&pairs(file.used_cmd_arguments))),
        }
    }

    /// Writes both sections from what this holds: one writer for the entries and
    /// for the values used before them.
    fn save(&self) -> anyhow::Result<()> {
        let mut file = read_file(&self.path);
        file.sticky_cmd_arguments = entries(
            self.args
                .iter()
                .map(|(kind, value)| (kind.as_str(), value.as_str())),
        );
        file.used_cmd_arguments = entries(
            self.used
                .entries()
                .iter()
                .map(|(kind, value)| (kind.as_str(), value.as_str())),
        );
        write_file(&self.path, &file)
    }

    /// Fills what the caller omitted, from the entries the spec declares.
    ///
    /// # Invariant
    ///
    /// A value lands only on an argument whose `kind` names it and the line left open.
    /// Sticky values precede defaults; a struct update is left alone because it states
    /// a delta rather than a value. See `docs/notes/tui-state.md`.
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
        if args.contains_key(&a.name) {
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
    /// `config`, and `workspace` over `config`). A sticky value precedes the field's
    /// default at every depth. An object no entry contributed to is left out instead
    /// of sent empty.
    fn fill_struct(&self, a: &ArgSpec, schema: &Value, args: &mut Args) {
        let stated = args.get(&a.name).cloned();
        let Some(value) = value_of(&self.args, schema, a.kind.as_deref(), stated.as_ref()) else {
            return;
        };
        if stated.as_ref() == Some(&value) {
            return;
        }
        args.insert(a.name.clone(), value);
    }

    /// What a line stated, as the entries its types keep.
    ///
    /// # Invariant
    ///
    /// Every stated field the schema knows is kept, including one with a default:
    /// the wider type keeps the whole object (merged into what it already held,
    /// because an update is a delta) and each field with a kind keeps its own.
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

    /// The entries in force, keyed by kind.
    pub fn entries(&self) -> &Entries {
        &self.args
    }

    /// The values each kind was used with before the one in force.
    pub fn used(&self) -> Arc<Used> {
        Arc::clone(&self.used)
    }

    pub fn get(&self, kind: &str) -> Option<&str> {
        self.args.get(kind).map(String::as_str)
    }

    /// States an entry without using it: `set_sticky` sets one by hand.
    pub fn set(&mut self, kind: &str, value: &str) -> anyhow::Result<()> {
        self.args.insert(kind.to_string(), value.to_string());
        self.save()
    }

    /// Makes a value the entry of its kind because a line or a click used it.
    fn use_value(&mut self, kind: &str, value: &str) -> anyhow::Result<()> {
        Arc::make_mut(&mut self.used).remember(kind, value);
        self.set(kind, value)
    }

    /// Makes related values sticky together: one click is one file write.
    fn use_values(&mut self, entries: &[(String, String)]) -> anyhow::Result<()> {
        let used = Arc::make_mut(&mut self.used);
        for (kind, value) in entries {
            used.remember(kind, value);
            self.args.insert(kind.clone(), value.clone());
        }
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
    outline_width: OutlineWidth,
    /// The width a fold took away, so an unfold restores it. Runtime only.
    outline_restore: usize,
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
            outline_width: OutlineWidth::load(client_home),
            outline_restore: protocol::DEFAULT_OUTLINE_WIDTH,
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

    pub fn outline_width(&self) -> OutlineWidth {
        self.outline_width
    }

    pub fn set_outline_width(&mut self, width: OutlineWidth) -> anyhow::Result<()> {
        width.save(&self.client_home)?;
        self.outline_width = width;
        Ok(())
    }

    /// Folds the outline away, or unfolds it to the width a fold took away.
    /// Answers the width now in force.
    pub fn toggle_outline(&mut self) -> anyhow::Result<usize> {
        let next = match self.outline_width.0 {
            0 => self.outline_restore.max(1),
            open => {
                self.outline_restore = open;
                0
            }
        };
        self.set_outline_width(OutlineWidth(next))?;
        Ok(next)
    }

    /// The harness home, for what a window reads from it (the skills on offer).
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Makes a value the sticky one because a line or a click used it.
    ///
    /// # Invariant
    ///
    /// Every caller is a use: a session a command or a click named, a setting an
    /// accepted command stated. An entry `set_sticky` states by hand was not used, so
    /// it is not remembered behind the entry in force. See `docs/notes/tui-state.md`.
    pub fn set_sticky(&mut self, kind: &str, value: &str) -> anyhow::Result<()> {
        self.sticky.use_value(kind, value)
    }

    /// Makes one gesture's related values sticky in a single save.
    pub fn use_sticky(&mut self, entries: &[(String, String)]) -> anyhow::Result<()> {
        self.sticky.use_values(entries)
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

/// Reads what is on disk so one writer keeps the other's section.
fn read_file(path: &Path) -> File {
    let Ok(text) = std::fs::read_to_string(path) else {
        return File::default();
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return File::default();
    };
    File::deserialize(value).unwrap_or_default()
}

fn write_file(path: &Path, file: &File) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, toml::to_string_pretty(file)?)?;
    Ok(())
}
