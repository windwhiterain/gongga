# `crates/server/src/fork.rs`

## module doc

Two repositories are read this way: the community roster (`agents`) and the shipped
content (`ship`). Both are official-upstream plus a machine's own commits, so the rule
is one file: fetch, fast-forward the official branch, rebase the personal branch onto
it, and never leave a half-finished rebase behind.

## OFFICIAL, PERSONAL

The branch names are defined here rather than in each caller, because two names for
one branch is how a pin drifts: `scripts/ship.sh` reads them out of this file, so the
publisher and the reader cannot disagree about which branch is. `local` has no
upstream by design — its commits are not meant to be pushed anywhere, and upstream
lands on it only by rebase.

## The rule: git is given its directories, never asked to find them

Every command here names `--git-dir` and `--work-tree`. `git -C <dir>` lets git answer
for the repository the path sits *inside*, so a `.git` that git will not read -- a clone
an interrupted run emptied -- makes the command read and write the *enclosing*
repository's config. Naming both directories removes the search, and with it the whole
class: a `.git` entry that is not a readable git directory makes git refuse and touch
nothing.

A path is a checkout this module may write to only if its **own `.git`** names a git
directory whose **common** directory is that same `.git` (`git_dir`, then `owned`).
Ownership is the common directory, not `--show-toplevel`: a worktree of somebody else's
repository has a toplevel of its own and still shares that repository's config, so
`remote set-url` there renames *their* origin. A bare legacy cache is the one case
asked differently -- `ship::adopt` names its git directory outright before converting
it, because a bare repository has no worktree to ask about.

That is how this project's own `origin` twice became the content repository's URL. A
test home lives inside the worktree (AGENTS.md asks for that), so a stale `<home>/ship`
is *inside this repository*; the old `.git`-exists test said "a clone is here", and
`ship::point` then ran `remote set-url origin <content url>` on the project itself,
logging `content origin follows this home's config from=<this repo's origin>`.
`Fork::exists` now answers no, `ship::resolve` stops with "is not a clone, so it is not
the shipped content", and `scripts/ship.sh` and `scripts/tui_live.py` ask the same
question the same way before they write anything.

Repairing the URL is half the repair. A fetch taken while it was wrong writes the
*content* repository's commits into `refs/remotes/origin/*`, and since the two histories
are unrelated, every reader compares them as "ahead 1000+, behind 100+" -- VSCode's
graph included, across all worktrees at once. `git fetch --prune origin` after the
`set-url` is what puts the remote-tracking refs back, and it is the step that was
missing every time the URL was fixed before.

## Fork::ensure, Fork::sync

`ensure` clones when the directory is absent and leaves anything else alone: a
directory this module did not clone is somebody else's, and both roots are read by the
server, not owned by it. `sync` is best effort by construction — a machine with no
route to the repository keeps what it has, and the caller decides what an unreadable
root means for it (`agents` warns, `ship` refuses to start only when it has nothing).
A silent network is the only thing tolerated: a mirror holding commits of its own is
refused, because every read below it is from that branch.

## fast_forward_official

The official branch moves without being checked out: `fetch . origin/main:main` moves
the ref and leaves the worktree alone, because a refresh in the background must not
move what a window is showing. A worktree already on that branch needs the ordinary
`merge --ff-only` instead — a refspec cannot move a branch that is checked out. A
non-fast-forward means somebody committed to the local official branch, and that is a
refusal rather than a stale branch: the mirror feeds every read below it, so leaving it
behind serves content nobody published while every publish check still passes. The
error names `reset --hard origin/main`; a machine's own commits belong on `local`,
which is rebased onto this branch and never the other way round.

The same refusal is made before any read, from `origin/main..main` alone
(`refuse_ahead`), because the refresh that would notice it runs in the background and
nothing reads its answer. A mirror merely behind the remote stays silent there: only a
commit the remote does not have is a refusal.

## rebase_personal

Only when the personal branch is the one checked out, for the same reason. A conflict
is undone, not left behind: a half-finished rebase blocks the next refresh and
confuses anyone typing `git status`. The branch keeps the commits it had, the conflict
is reported, and the next refresh tries again — a person resolves it when they are
ready, never the server.

## Fork::content, Fork::blob

`content` is the commit a root's content *is*: the personal branch when there is one,
the official branch otherwise, and HEAD as the last answer. `blob` reads one file at
one commit through `git show`, which is how content that is not checked out is read —
and it is what makes the protocol walk (`ship`) possible without a worktree.

## git, git_ok, bounded, program

`git -C <dir>` so one checkout is asked about instead of the process's directory.
`bounded` is git bounded by its own silence rather than by duration: a stalled transfer
and a credential prompt are what hang a start, and a slow transfer is still allowed to
finish. `GIT_TERMINAL_PROMPT=0` and `BatchMode=yes` are the other half of that — a
prompt has no console to appear on, and it would wait forever for one.
