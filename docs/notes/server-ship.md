# `crates/server/src/ship.rs`

## module doc

The harness ships three kinds of thing a user should be able to edit: the config, the
skills that speak about the server, and the Python surface a skill imports. None of them
belongs in this repository, because a file in the working tree is a file a project's own
edits and the harness's updates fight over. They live in a content repository, which a home
keeps as a checkout and **reads in place**: there is no install step, no copy beside the
checkout, and therefore no base, no merge and no conflict to converge.

That is the whole design. A home's config is `<checkout>/<declared config>`, its own skills
are `<checkout>/<declared skills>/<name>`, and `GONGGA_SKILL_LIB` names
`<checkout>/<declared python>`. An edit in the checkout is an edit here.

## MANIFEST, link

`ship.toml` is compiled in, and it names no commit: the newest one at the exact
`protocol` is read, so content moves by a restart rather than by a rebuild. A fetched tip
that speaks another protocol is walked back along the official history to the newest commit
that speaks this build's, and the checkout is reset onto it (SPEC `## Git Managed Config`):
a home a newer build left on a later protocol starts here again. A history with no commit
at this protocol refuses start. `protocol` is the one number that can force a rebuild, so
it moves only when the *shape* of the content changes. A manifest that does not parse is a
build bug, so `link()` panics instead of degrading into a server that reads nothing.

That number is two things, because one commit declares both. It is the shape of the content
a home reads, and the shape of the state written beside it: `schema_tables.sql` and
`schema_triggers.sql` are compiled into the server and into the client's copy of it. So a
change to either schema file raises `protocol` even when the content could read both -- a
copy stamped with the older number is one no build of this protocol can read as rows.

Two answers, most specific first: `GONGGA_SHIP_URL` (one run: a test, a shell) and the
compiled URL. A home may name its own repository too, in `[ship] url`; that one cannot be an
answer here, because the config that holds it lives *inside* the checkout the URL would have
to name first. It is applied by `update`, and a change to it lands on the same start:
point `origin`, fetch, settle, then replace the live answer.

## Roots, checkout

Two roots, because the two kinds of content have different lifetimes. This repository owns
the config, the skills that describe *this server* and the Python surface: they are the
checkout in the home (`<home>/ship`). The machine's skills -- `proxy`, `remote`,
`computer_use`, `web-search` -- are the community clone's, which `agents::link_skills` puts in
`~/.agents/skills`. Installing those into a home would give one machine five copies of the
same procedure, so they are not here at all.

The checkout is kept the way the community roster is (`fork`): on `main`, fast-forwarded. A legacy `ship.git` bare cache is not adopted; a missing checkout is
cloned from the configured URL.

## Declared, declared_at

What the content says about itself, read from the commit it is read from: the protocol it
speaks, which path is the config, where the skills live, which path is the Python surface,
which paths an earlier commit left on the machine. It is parsed rather than copied into this
binary because a mapping is a fact about *that* repository's history: moving a skill or
retiring a path must not need a rebuild.

`commands` is the one entry that places nothing anywhere: it names the functions this content
publishes as commands of the home's own (see `server-content-commands.md`).

## update resolution, settle

`update` fetches into `refs/remotes/origin/main` without moving any local branch, then reads
`ship.toml` at that fetched tip (`Fork::blob`). A tip that speaks this build's protocol is
adopted as before. A tip of another protocol is walked back: `newest_at` reads
`ship.toml` along the tip's first-parent history and takes the newest commit that speaks
this build's protocol. A personal branch that speaks it wins, because a personal change is
the home's content; otherwise `Fork::align_official` resets the official branch to that
commit and the tree settles there -- so a home whose checkout a newer build left on its
protocol is reset to the newest content this build can read. No commit at this protocol
anywhere in that history is the exact-mismatch refusal. The build takeover (starting a
build of the new protocol) is the only event that moves a home's content protocol forward.
Git belongs to this writing/recovery path, not validation.

`settle` is what makes the adopted commit the one on disk, because nothing is copied: the
files a home reads are the checkout's own working tree, so the tree has to *be* the content
this build reads. In the normal start it already is, and `settle` runs no git at all. When the
resolved commit differs, git moves the tree there -- onto the branch that names that commit,
or detached when no branch does -- and logs it. Work in the tree that would have to go is a
refusal: it is the reader's, and discarding it is not the server's to do.

## validate, update, inspect

`validate` is the synchronous start step and never reads `.git` or starts Git. It reads
only the working tree's `ship.toml`, requires its protocol to match this build, and checks
the declared config/skills/python paths. Whether the checkout is old, ahead, behind or on
the wrong ref is `update`'s concern. Validation leaves the commit identity empty and never
clones, fetches, checks out or tidies anything.

`update` is the only writing path. It clones a missing checkout, points `origin` at the URL
the config names, fetches remote-tracking refs, inspects the fetched tip's protocol, adopts
it when it matches (fast-forward `main`, rebase `local`, settle, tidy), or resets the
checkout to the newest commit at this build's protocol when the tip speaks another, and
replaces the live answer. Every call fetches again: callers share an in-flight fetch, and a
finished one is never a reason to skip the next update -- `update_ship` on demand is how
content arrives (SPEC `## Filesystem Refresh`). Normal startup spawns it on its own thread
after the port binds and never joins it; a tip that speaks another protocol is logged and
the newest commit of this one is what the update settles.

Validation failure is the one exception: when update may recover the home, startup awaits
that update and validates again. A missing checkout, a checkout on another protocol's
commit, or a checkout with no readable protocol takes this path. If the second validation
still fails, the start refuses. A valid checkout never waits for the network.

`inspect` is the same read-only validation used by `--check-config` before a handover.

## Paths, and what reads them

`paths_of` is the only place the mapping becomes paths, and it refuses a declared path that
climbs out of the checkout (`safe_relpath`) or that is not there. `skills(home)`, `python(home)`
and `config(home)` are the same answer for a caller that holds only the home:
`tools::skill::roots` for the harness bucket, `GONGGA_SKILL_LIB` and the `gongga-cli` shim for
the Python surface, and `config::load_with_home` for the config.

## tidy

An older build installed copies: `<home>/config.toml`, `<home>/lib/*.py`, and the
`.ship-base/` it merged them against. They are no longer read, and `tidy` takes them away
during `update`, whether that update ran in the background or as validation recovery. Its
rule is bytes, because provenance is not on disk:

| path | goes when | stays when |
| --- | --- | --- |
| `<home>/config.toml` | its bytes are the content's config | it differs: kept, and named in the log |
| `<home>/lib/<file>` | the content's `python` tree has that name and the bytes are its | it differs, or the name is not the content's |
| `<home>/.ship-base`, `<home>/.ship-pin` | always: a record of a merge that no longer happens | -- |
| `<machine>/<retired path>` | always: the content dropped a path an earlier commit installed there | -- |

A copy that differs -- an older protocol's, or one somebody edited -- stays exactly where it
is and is named in the log. That is a cleanup, not a decision about whose work a file is, and
a stale copy is no longer read by anything.

`retired_python::retire` runs first, for the three names an older *build* wrote into
`<home>/lib` from its own bytes: those are not the content's bytes, so only that module can
recognise them.

## safe_relpath

A repository path becomes a path under the checkout, and a path like `../../server.key` would
otherwise write outside it. Refusing on `..`, on an absolute path and on a drive letter, and
accepting only `Normal` components, is cheaper than trusting the content repository.

## Report

There is none any more. What a start has to say is one line -- the commit, the config, the
skills and the Python surface it reads -- plus a line per file `tidy` took away and a line
per copy it left because it was not the content's.

## Refresh while running

A start reads the checkout it already has and publishes its greeting catalog from it; the
one-shot start `update` then fetches the official tip and settles the checkout to the newest
commit at this build's protocol (a tip of another protocol is walked back, never adopted),
so a skill installed by that fetch lands *after* the greeting catalog was built. After it settles,
the harness calls `commands::refresh_catalog` itself -- the same door `update_skills` uses --
so a running client sees the new skill's commands and declared config fields without
reconnecting (the client applies a `Commands` event through `Catalog::set_commands`).

There is no stamp check, no poll and no periodic remote fetch: `update_skills` re-reads the
skill declarations and republishes the catalog, and `update_ship` fetches and settles content
on demand then refreshes. The agent calls these after it edits the files; the harness calls
them after it writes them. See SPEC `## Filesystem Refresh`.
