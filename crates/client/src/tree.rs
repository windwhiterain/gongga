//! The session list as a tree: every prefix of a name is a row.
//!
//! # Invariant
//!
//! One projection per layout: [`rows`] is the only place a name is cut into
//! segments, and the frame, the click and the scroll bound all read what it
//! returned, so a row cannot be drawn on one line and clicked on another.
//! See `docs/notes/client-tree.md`.

use std::collections::{BTreeSet, HashMap};

use crate::Listed;

/// What a session is doing, as the list shows it in one column.
///
/// # Invariant
///
/// Ordered by how much attention it asks for, so a group row reports the strongest
/// of what it holds without a second order to keep in step with this one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// A session that needs nothing, and a group whose sessions all do.
    #[default]
    Idle,
    /// At least one session under this row is waiting for a tool call.
    Wait,
    /// At least one session under this row is working.
    Running,
    /// A session under this row stopped while it was not shown.
    Stopped,
    /// At least one session under this row stopped with an error.
    Error,
}

impl Mark {
    /// The status word the announcement used, as a mark. An unknown word is idle.
    pub fn of(word: &str) -> Self {
        match word {
            "running" => Mark::Running,
            "wait" => Mark::Wait,
            "error" => Mark::Error,
            _ => Mark::Idle,
        }
    }
}

/// One row of the list: a session, a group, or a name that is both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The name this row stands for: a session's own name, or a prefix of one.
    pub name: String,
    /// What the row draws: the last segment of `name`, or a marked root's whole path.
    pub label: String,
    /// How many segments precede `label`; the row's indent is two columns each.
    pub depth: usize,
    /// Whether a session is named exactly this -- and not only its children.
    pub session: bool,
    /// Whether any name goes on below this row.
    pub group: bool,
    /// The strongest mark of this row and everything under it.
    pub mark: Mark,
    /// Whether this row's children are folded away. Only a group can be.
    pub collapsed: bool,
    /// Whether this path is itself marked; a session under a marked path draws
    /// unmarked unless its own path is marked too.
    pub marked: bool,
}

impl Row {
    /// The columns this row's segment is indented by: two for each group above it.
    pub fn indent(&self) -> usize {
        2 * self.depth
    }

    /// The columns before this row's marker, counted from the list's left edge.
    ///
    /// # Invariant
    ///
    /// The frame and the click both place the marker here: the pin column and its
    /// space, then the status column and its space, then the indent.
    pub fn marker_column(&self) -> usize {
        4 + self.indent()
    }

    /// The column a fold is drawn in: `|` when this row is folded, nothing otherwise.
    ///
    /// # Invariant
    ///
    /// Nothing at all on an expanded row, because a column held open for a gesture is
    /// a column the names do not get. The label starts in this column instead, so a
    /// folded row's label sits one column right of its siblings' -- which is what
    /// `|lab` above `lab` means.
    pub fn marker(&self) -> &'static str {
        match self.group && self.collapsed {
            true => "|",
            false => "",
        }
    }
}

/// The session list as the frame draws it: the tree above, the marks below.
///
/// # Invariant
///
/// One partition of the list: a session a marked path covers is drawn in `marked`
/// and nowhere in `tree`. Both are trees built by the same rules; the bottom one
/// is cut at the shortest marked path, its root at depth zero with its whole name.
/// See `docs/notes/client-tree.md`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rows {
    /// The sessions no mark covers, and every prefix of one.
    pub tree: Vec<Row>,
    /// The marked paths and every session under them, in the same tree shape.
    pub marked: Vec<Row>,
}

/// One node of a tree being built, before it is a row.
struct Node {
    name: String,
    label: String,
    depth: usize,
    children: Vec<usize>,
    session: bool,
    /// What this node's own session is doing; `Idle` when it names no session.
    own: Mark,
    /// The strongest mark of everything under this node, itself included.
    under: Mark,
    /// The place of the newest session under this node; `None` is none under it.
    latest: Option<usize>,
    /// Whether this path is in the marked set.
    marked: bool,
}

/// One name a tree grows from.
struct Seed<'a> {
    name: &'a str,
    /// The session this name is: its mark and place in the layout; `None` is a
    /// marked path that names no session.
    own: Option<(Mark, usize)>,
}

/// The list's rows: the tree of what no mark covers, and the tree of the marks.
///
/// # Invariant
///
/// A pin is derived from `marks` (`protocol::marked_by`), never a row's column. A
/// session no mark covers is in `tree` and every marked path and covered session is
/// in `marked`. Siblings keep the layout's order, a group standing where its newest
/// session is; a node with no session sorts after them, by name.
/// See `docs/notes/client-tree.md`.
pub fn rows(
    listed: &[Listed],
    marks: &BTreeSet<String>,
    folded: &BTreeSet<String>,
    unseen: &BTreeSet<String>,
) -> Rows {
    let mut plain: Vec<Seed<'_>> = Vec::new();
    let mut pinned: Vec<(&str, Mark, usize)> = Vec::new();
    for (place, listed) in listed.iter().enumerate() {
        let mark = mark_of(listed, unseen);
        match protocol::marked_by(&listed.name, marks) {
            true => pinned.push((listed.name.as_str(), mark, place)),
            false => plain.push(Seed {
                name: listed.name.as_str(),
                own: Some((mark, place)),
            }),
        }
    }
    Rows {
        tree: build(&plain, "", folded, marks),
        marked: marked_tree(marks, &pinned, folded),
    }
}

/// The bottom section: one tree per shortest marked path.
///
/// # Invariant
///
/// Every marked path and every session a mark covers is a row exactly once: a name
/// belongs to the first marked prefix the set holds, that path is the root of its
/// tree, and a mark below another mark is a row of the same tree rather than a
/// second root. See [`rows`].
fn marked_tree<'a>(
    marks: &'a BTreeSet<String>,
    sessions: &[(&'a str, Mark, usize)],
    folded: &BTreeSet<String>,
) -> Vec<Row> {
    let mut roots: Vec<&String> = Vec::new();
    let mut seeds: HashMap<&String, Vec<Seed<'a>>> = HashMap::new();
    let mut places: HashMap<&String, usize> = HashMap::new();
    for path in marks {
        let Some(root) = root_of(path, marks) else {
            continue;
        };
        if root == path {
            roots.push(root);
        }
        seeds.entry(root).or_default().push(Seed {
            name: path.as_str(),
            own: None,
        });
    }
    for &(name, mark, place) in sessions {
        let Some(root) = root_of(name, marks) else {
            continue;
        };
        seeds.entry(root).or_default().push(Seed {
            name,
            own: Some((mark, place)),
        });
        places
            .entry(root)
            .and_modify(|held| *held = (*held).max(place))
            .or_insert(place);
    }
    roots.sort_by(|a, b| match (places.get(a), places.get(b)) {
        (Some(one), Some(other)) => one.cmp(other).then_with(|| a.cmp(b)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(b),
    });
    let mut rows = Vec::new();
    for root in roots {
        let Some(taken) = seeds.get(root) else {
            continue;
        };
        rows.extend(build(taken, root.as_str(), folded, marks));
    }
    rows
}

/// The shortest marked path that covers `name`: the root of the tree it stands in.
///
/// # Invariant
///
/// The first prefix the set holds, so a mark below a marked path belongs to the
/// marked path above it. `None` is a name no mark covers, which no caller has: only
/// marked paths and the sessions they cover are sent here.
fn root_of<'a>(name: &'a str, marks: &'a BTreeSet<String>) -> Option<&'a String> {
    name.match_indices('/')
        .map(|(at, _)| &name[..at])
        .chain(std::iter::once(name))
        .find(|prefix| marks.contains(*prefix))
        .and_then(|prefix| marks.get(prefix))
}

/// One tree's rows, from its seeds.
///
/// # Invariant
///
/// An empty `floor` is the top tree, which starts at the top of the hierarchy; a
/// path is the root of a marked tree, which stands at depth zero and draws its
/// whole name, with its descendants' indents counted from it. One rule for both,
/// so a row cannot be indented by one tree's arithmetic and placed by another's.
fn build(
    seeds: &[Seed<'_>],
    floor: &str,
    folded: &BTreeSet<String>,
    marks: &BTreeSet<String>,
) -> Vec<Row> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();
    let floor_depth = floor.split('/').filter(|part| !part.is_empty()).count();
    let base = floor_depth.saturating_sub(1);
    if !floor.is_empty() {
        let at = nodes.len();
        nodes.push(Node {
            name: floor.to_string(),
            label: floor.to_string(),
            depth: 0,
            children: Vec::new(),
            session: false,
            own: Mark::Idle,
            under: Mark::Idle,
            latest: None,
            marked: marks.contains(floor),
        });
        index.insert(floor.to_string(), at);
        roots.push(at);
    }
    for seed in seeds {
        let segments: Vec<&str> = seed.name.split('/').collect();
        let mut prefix = String::new();
        let mut parent: Option<usize> = None;
        for (at, segment) in segments.iter().enumerate() {
            if at > 0 {
                prefix.push('/');
            }
            prefix.push_str(segment);
            // Above the floor is not this tree's: the marked section starts at the
            // mark, and what stands above it is not drawn.
            if at + 1 < floor_depth {
                continue;
            }
            let place = match index.get(prefix.as_str()) {
                Some(&place) => place,
                None => {
                    let place = nodes.len();
                    let label = match floor_depth > 0 && at + 1 == floor_depth {
                        true => prefix.clone(),
                        false => (*segment).to_string(),
                    };
                    nodes.push(Node {
                        name: prefix.clone(),
                        label,
                        depth: at - base,
                        children: Vec::new(),
                        session: false,
                        own: Mark::Idle,
                        under: Mark::Idle,
                        latest: None,
                        marked: marks.contains(prefix.as_str()),
                    });
                    index.insert(prefix.clone(), place);
                    match parent {
                        Some(parent) => nodes[parent].children.push(place),
                        None => roots.push(place),
                    }
                    place
                }
            };
            // Every row above this one holds this session too, so a group among
            // them answers for it.
            if let Some((own, at_place)) = seed.own {
                nodes[place].under = nodes[place].under.max(own);
                nodes[place].latest = Some(
                    nodes[place]
                        .latest
                        .map_or(at_place, |held| held.max(at_place)),
                );
            }
            parent = Some(place);
        }
        if let (Some(last), Some((own, _))) = (parent, seed.own) {
            nodes[last].session = true;
            nodes[last].own = nodes[last].own.max(own);
        }
    }
    // A row's place is the last index under its name, so a group moves as one.
    // See `docs/notes/client-tree.md`.
    roots.sort_by(|&a, &b| node_order(&nodes, a, b));
    for at in 0..nodes.len() {
        let mut children = std::mem::take(&mut nodes[at].children);
        children.sort_by(|&a, &b| node_order(&nodes, a, b));
        nodes[at].children = children;
    }
    // Depth first without recursion: a name is arbitrarily deep and a stack is not.
    let mut rows = Vec::with_capacity(nodes.len());
    let mut stack: Vec<usize> = roots.iter().rev().copied().collect();
    while let Some(at) = stack.pop() {
        let node = &nodes[at];
        let collapsed = !node.children.is_empty() && folded.contains(node.name.as_str());
        rows.push(Row {
            name: node.name.clone(),
            label: node.label.clone(),
            depth: node.depth,
            session: node.session,
            group: !node.children.is_empty(),
            mark: match node.session {
                true => node.own,
                false => node.under,
            },
            collapsed,
            marked: node.marked,
        });
        if collapsed {
            continue;
        }
        stack.extend(node.children.iter().rev().copied());
    }
    rows
}

/// The order two nodes stand in: by the place of the newest session under a node.
///
/// # Invariant
///
/// A node with no session under it sorts after every node that has one, and by name
/// among themselves; the order is total, so the frame draws the same rows each time.
fn node_order(nodes: &[Node], a: usize, b: usize) -> std::cmp::Ordering {
    match (nodes[a].latest, nodes[b].latest) {
        (Some(one), Some(other)) => one
            .cmp(&other)
            .then_with(|| nodes[a].name.cmp(&nodes[b].name)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => nodes[a].name.cmp(&nodes[b].name),
    }
}

/// The mark of one session: what it is doing, or that it stopped unseen.
///
/// # Invariant
///
/// An error keeps its own mark: the failure is the stronger fact, and it is
/// already the loudest mark in the column. See `docs/notes/client-tree.md`.
fn mark_of(listed: &Listed, unseen: &BTreeSet<String>) -> Mark {
    let mark = Mark::of(&listed.status);
    if mark == Mark::Idle && unseen.contains(&listed.name) {
        return Mark::Stopped;
    }
    mark
}
