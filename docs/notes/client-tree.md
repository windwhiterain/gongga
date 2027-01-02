# client/tree.rs

## Why a tree at all

SPEC gives a session a `/`-separated name, and the list was a column of those names.
Every name drawn whole means the shape a person chose -- `work/api`, `work/web`,
`work/lib` -- is invisible: three rows that differ in their last four characters,
and no way to fold away the half of the list that is not being read. A tree says the
same thing in the same width: each name becomes its segments, and each segment is
its own row.

## Row

One row of the list. `name` is what the row stands for, `label` is what it draws --
the last segment. The two differ on purpose: the list draws `api` under `work`, and a
command, a click or a window header still names `work/api`. The root of a marked tree
is the one exception: it is drawn in the fixed bottom section by its whole path,
`depth` 0, because its ancestors are not in that section.

`marked` is whether this row's own path is in the marked set (`Layout.marks`, server
state). It is never a session's column: a mark is a path, so the session under a
marked path draws unmarked until its own path is marked too.

`session` and `group` are two facts about one row, because a name can have both. A
session called `work` and a session called `work/api` draw one row for `work` that is
a session *and* a group: a click on its name does what a click on a name does, and a
click on its marker folds what is under it. Splitting them into two rows would be the
list lying about how many sessions exist, and dropping either would make one of the
two gestures unreachable.

`mark` is two facts kept apart: `own` is what this row's own session is doing, and
`under` is the strongest status of everything beneath it, `Mark`'s order being that
strength: error, stopped, running, wait, idle. A row that names a session draws `own`; a row
that only groups draws `under`, so a folded group still says whether something inside
it needs attention -- the one thing a fold is expected to hide and must not.

The split is the user's 2026-11-05 report: a session drawn beside the list went yellow
while it was idle, because a child it happens to be the parent of had stopped unseen,
and a row is also a group whenever anything is named under it. The row an operator
clicks to open a window has to answer for that window; a parent's own state is not news
about its children, and the children that are news are drawn under it.

`stopped` sits below `error` and above `running`: it is a session that finished while
the operator was not looking at it, which asks for a look, but it is not a failure and
it is not work in progress. A group that holds both a running session and one that
stopped unseen says `stopped`, because the one that needs the operator is the one that
is done.

`wait` sits below `running` and above `idle`: the turn is still active, but it is
waiting for a tool call rather than work in the model. A group containing both says
`running`, because the stronger fact is that something is actively working.

## marker, marker_column, indent

The marker is **one** column and it exists only while the row is folded: `|lab` folded,
`lab` expanded. The column is not held open in the expanded case -- a column reserved
for a gesture is a column the names never get, and the list is the narrowest part of the
window that already spends two columns per level on indent.

That cost one thing the reserved column had: the `|` of a folded row is also the only
place that could unfold it, so an expanded group has nothing to click. The name is not
free either -- on a row that names a session it toggles the window -- which leaves the
status column, the one part of the row that is not text, and the pin column before it
belongs to the mark. `list_at` therefore answers `fold` for the `|` of a folded row
*and* for the status column of any group row, and the two targets are the same
decision: whether this click folds the row.

The consequence is a one-column shift: a folded row's label sits one column right of the
row below it. That is what `|lab` over `lab` reads as, and it is where the space was
saved -- the alternative, a blank in every expanded row, keeps the labels in one column
by paying a column on every row of the list.

The indent is what says whose child a row is: two columns per enclosing group, spaces,
painted as structure. It is not a marker and no click reads it.

The column is not `2 + 2 * depth` by accident -- it is the status column and its space
(two, counted from the list's left edge), then the indent, which is two columns per
enclosing group.

## rows

The projection: one pass over the announcement, building nodes keyed by full name,
then a depth-first walk that skips a folded node's children.

The unseen set is the third thing the projection reads: a session that stopped while it
was not drawn is marked `stopped` instead of `idle`, so the list says that something
finished where the operator was not looking. An error keeps its own mark -- the failure
is the stronger fact, and it is already the loudest mark in the column (`mark_of`).

Siblings keep the order the layout hands over -- the session whose turn ended longest
ago first, the one that just finished last. A group takes the place of the **newest**
session it holds, which is the last index under its name: the subtree is one thing
under the fold, so it stands where the work in it stands, and a group that holds one
old name and one that just finished is drawn once, at the bottom, not once per child.
The user's 2026-11-13 report: a group appeared where its *first* session was, so
`work/api` finishing a turn still drew `work` above every name that had not moved,
far from the row that said so.

That order is the announcement read backwards: the store lists the last-ended turn
first, and `Client::layout` reverses it, because a frame reads like a transcript --
what arrived last is at the bottom, and the session that has just finished is where
the next one will be. The alternative, sorting siblings by name, would keep the
tree's rows still while sessions come and go; it was not taken because the list's
order is how a person finds the session they were just working on.

The cost is real and it was taken deliberately: a turn ending moves its row to the
bottom of the list. A name's row therefore is not the place the operator left it; the
list is a record of what happened, ordered by when it happened.

The split beside it does not move. `Client::layout` gives `shown` its own order --
the sessions oldest first, by when they were made -- because a pane is where the
operator is *reading*, and a turn finishing in another session must not slide the
paragraph under the pointer. The two orders answer different questions: the list
"where is the session I was just working on", the split "where is the window I was
reading", and only the first of them is about turn ends.

The walk is a stack, not recursion: depth is whatever the operator typed, and a
hundred-segment name must not be a stack overflow in the frame that draws it. A
segment that is empty never reaches here -- `session::checked_name` refuses it -- and
if one did, it would be a row drawn as nothing rather than a panic.

A folded node keeps its own row and drops its children; nothing is removed from
`nodes`, so unfolding costs no data and `folded` holding a name that no longer exists
costs one string that matches nothing.

## The marks are a tree too

`Layout.marks` is the marked path set, and `rows` returns two trees from one rule:
`tree` holds the sessions no mark covers, `marked` holds the marked paths and every
session under them. The two are one partition of the list -- a session a mark covers
is in `marked` and nowhere in `tree` -- and both are built by the same segment split,
the same fold column and the same sibling order.

The bottom tree is cut at the **shortest** marked paths: the root is the mark the
operator made and stands at depth zero with its whole path as the label, so a mark
does not indent under ancestors nobody marked. Every marked path and every session a
mark covers is a row exactly once: a name belongs to the first marked prefix the set
holds, and a mark below another mark is a row of that tree rather than a second root.
A marked path no session stands under is a row like any other -- a group when marks or
sessions sit below it -- and it sorts after the nodes that do have a session, by name,
where a node with a session keeps the place of its newest one.

## Folding is a view

The folded set lives in `Panes`, beside the scroll offsets, and a click on a marker
rebuilds `list_rows` immediately -- not in the frame. A frame is drawn from these
rows, and the click reads the same rows, so the shape the operator folded is the shape
the next click is tested against.

It is not written down anywhere: like an opened `abstract`, it is what the window is
doing, not what the server holds. Relaunching the client shows every group unfolded.
That was chosen over a new client command (`client.toml` entry) because a name can be
folded from a click only, the state is one keystroke from being remade, and a stored
one raises a question with no good answer -- what does a fold mean for a group whose
sessions the server has since deleted?
